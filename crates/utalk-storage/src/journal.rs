//! Serialize datagrams into durable desktop events in receive order.
use super::{Error, Extra, History, Message, Result};
use serde::Serialize;
use std::{collections::HashMap, net::SocketAddrV4};
use utalk_core::{
    Event, Peer, Stage, Transfer,
    rooms::{Seat, Update},
};

pub const ECHO_KEY: &str = "local:echo";

pub fn peer_key(peer: &Peer) -> Result<String> {
    if (peer.nwt_thread || (peer.discovery_only && peer.user.is_empty() && peer.host.is_empty()))
        && peer.client == utalk_core::Client::Nwt
        && let Some(uid) = &peer.nwt_uid
    {
        // The native key stays scoped to this address even if the UID moves.
        return Ok(format!("nwt:{}:{uid}", peer.addr));
    }
    if let Some(f) = &peer.fingerprint {
        return Ok(format!("device:{f}"));
    }
    Ok(serde_json::to_string(&(peer.addr, &peer.user, &peer.host))?)
}

#[derive(Clone, Debug, Serialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum Notice {
    Revisions {
        key: String,
        messages: Vec<Message>,
    },
    Room {
        seat: Seat,
    },
    Revised {
        key: String,
        message: Message,
    },
    Online {
        key: String,
        peer: Peer,
    },
    Offline {
        key: String,
        last_seen: Option<i64>,
    },
    Message {
        key: String,
        message: Message,
    },
    Receipt {
        key: String,
        id: i64,
        delivered: bool,
    },
    Transfer {
        key: String,
        item: Transfer,
    },
    Warning {
        detail: String,
    },
}

pub struct Journal {
    db: History,
    echo: Option<SocketAddrV4>,
    live: HashMap<SocketAddrV4, (String, Peer)>,
    pending: HashMap<(SocketAddrV4, u64), (String, Vec<i64>)>,
    // A download can outlive the live peer or its address assignment.
    transfers: HashMap<String, String>,
    receipts: HashMap<(SocketAddrV4, u64), (String, i64, usize)>,
    uploads: HashMap<String, (String, i64, usize)>,
}

impl Journal {
    pub fn new(db: History, echo: Option<SocketAddrV4>) -> Self {
        Self {
            db,
            echo,
            live: HashMap::new(),
            pending: HashMap::new(),
            transfers: HashMap::new(),
            receipts: HashMap::new(),
            uploads: HashMap::new(),
        }
    }

    pub async fn push(&mut self, event: Event) -> Result<Option<Notice>> {
        let segment = match &event {
            Event::Incoming { segment, .. } => *segment,
            _ => 0,
        };
        let outgoing = matches!(
            event,
            Event::Outgoing { .. } | Event::Reply { outgoing: true, .. }
        );
        let mut extra = match &event {
            Event::Reply { quote, .. } => Some(Extra::Quote(quote.clone())),
            _ => None,
        };
        let delivered = matches!(event, Event::Delivered { .. });
        Ok(Some(match event {
            Event::Space(event) => match *event {
                Update::Roster(seat) => {
                    self.db.roster(&seat).await?;
                    Notice::Room { seat }
                }
                Update::Text(plan) => {
                    let key = plan.seat.key();
                    let peer = plan.seat.peer();
                    let grant = super::room_text::Authorization {
                        owner: plan.seat.room.owner,
                        automatic: plan.automatic,
                        identities: plan.identities,
                    };
                    let message = self
                        .db
                        .append(
                            &key,
                            &peer,
                            plan.packet,
                            plan.text,
                            true,
                            Some(Extra::RoomText(plan.details, grant)),
                        )
                        .await?;
                    if let Some(details) = &message.details {
                        for (i, delivery) in details.deliveries.iter().enumerate() {
                            if let Some(route) = delivery.route {
                                self.receipts.insert(route, (key.clone(), message.id, i));
                            }
                        }
                    }
                    Notice::Message { key, message }
                }
                Update::TextResult(result) => {
                    let route = result.route;
                    let Some((key, message, index)) = self.db.text_result(result).await? else {
                        return Ok(None);
                    };
                    if let Some(route) = route {
                        self.receipts
                            .insert(route, (key.clone(), message.id, index));
                    }
                    Notice::Revised { key, message }
                }
                Update::Message {
                    seat,
                    packet,
                    text,
                    details,
                    file,
                } => {
                    let key = seat.key();
                    let outgoing = details.author.id == seat.me;
                    // A retransmission can arrive after the in-memory window expires
                    // or after reopening the app. Never count it as unread twice.
                    if !outgoing && sqlx::query_scalar::<_,bool>(
                        "SELECT EXISTS(SELECT 1 FROM received_posts WHERE thread=? AND author=? AND post=?)"
                    ).bind(&key).bind(&details.author.id).bind(&details.id).fetch_one(&self.db.0).await?{
                        return Ok(None)
                    }
                    let message = self
                        .db
                        .append(
                            &key,
                            &seat.peer(),
                            packet,
                            text,
                            outgoing,
                            Some(Extra::Room(details, file)),
                        )
                        .await?;
                    if let Some(d) = &message.details {
                        for (i, r) in d.deliveries.iter().enumerate() {
                            if matches!(r.status.as_str(), "queued" | "offline") {
                                continue;
                            }
                            if let Some(uid) = &r.uid {
                                self.uploads
                                    .insert(uid.clone(), (key.clone(), message.id, i));
                            } else if let Some(route) = r.route {
                                self.receipts.insert(route, (key.clone(), message.id, i));
                            }
                        }
                    }
                    if !outgoing && let Some(file) = &message.transfer {
                        self.transfers.insert(file.uid.clone(), key.clone());
                    }
                    Notice::Message { key, message }
                }
                Update::Recall {
                    addr,
                    room,
                    author,
                    target,
                    outgoing,
                } => {
                    let (key, device) = if let Some(room) = room {
                        (format!("room:{room}"), author)
                    } else {
                        let Some((key, peer)) = self.live.get(&addr) else {
                            return Ok(None);
                        };
                        if let Some(uid) = author.strip_prefix("nwt:") {
                            if !peer.native_chat
                                || peer.changed
                                || peer.nwt_uid.as_deref() != Some(uid)
                                || peer.fingerprint.is_some()
                            {
                                return Ok(None);
                            }
                            (key.clone(), author)
                        } else {
                            let Some(node) = &peer.node else {
                                return Ok(None);
                            };
                            if !outgoing && author != *node {
                                return Ok(None);
                            }
                            (key.clone(), node.clone())
                        }
                    };
                    let mut messages = self.db.redact(&key, &device, &target, outgoing).await?;
                    match messages.len() {
                        0 => return Ok(None),
                        1 => Notice::Revised {
                            key,
                            message: messages.pop().unwrap(),
                        },
                        _ => Notice::Revisions { key, messages },
                    }
                }
            },
            Event::Online { peer } => {
                let peer = if self.echo.is_none() {
                    self.db.remember_nwt(&peer).await?
                } else {
                    peer
                };
                let key = if let Some(echo) = self.echo {
                    if peer.addr != echo {
                        return Ok(None);
                    }
                    ECHO_KEY.to_owned()
                } else {
                    // A changed user on a reassigned endpoint must not see the old thread.
                    peer_key(&peer)?
                };
                self.live.insert(peer.addr, (key.clone(), peer.clone()));
                Notice::Online { key, peer }
            }
            Event::Offline { addr, last_seen } => {
                let Some((key, peer)) = self.live.remove(&addr) else {
                    return Ok(None);
                };
                let last_seen = (self.echo.is_none() && super::directory::trackable(&peer))
                    .then_some(last_seen);
                if let Some(at) = last_seen {
                    // A failed cache update must never leave a closed session online.
                    if let Err(e) = self.db.seen_until(&peer, at).await {
                        eprintln!("更新通讯录时间失败 {e}");
                    }
                }
                Notice::Offline { key, last_seen }
            }
            Event::Reply {
                addr,
                id,
                text,
                document,
                ..
            }
            | Event::Outgoing {
                addr,
                id,
                text,
                document,
            }
            | Event::Incoming {
                segment: _,
                addr,
                id,
                text,
                document,
            } => {
                if self.echo.is_some_and(|a| a != addr) {
                    return Ok(None);
                }
                let (key, peer) = self.live.get(&addr).ok_or(Error::NoPeer)?;
                // Existing device context carries an opaque Classic key so v2 archives
                // retain the message UUID without changing the receipt packet number.
                if let Some(doc) = document
                    && let Some(uid) = peer.nwt_uid.as_deref()
                    && peer.native_chat
                {
                    let mut scope = format!("nwt:{uid}:{doc}");
                    if segment > 0 {
                        scope.push_str(&format!(":t{segment}"));
                    }
                    if !outgoing && sqlx::query_scalar::<_,bool>("SELECT EXISTS(SELECT 1 FROM message_context c JOIN messages m ON m.id=c.id WHERE c.device=? AND m.thread=? AND m.status IS NULL)").bind(&scope).bind(key).fetch_one(&self.db.0).await?{
                        return Ok(None);
                    }
                    extra = Some(Extra::Classic(
                        scope,
                        match extra {
                            Some(Extra::Quote(q)) => Some(q),
                            _ => None,
                        },
                    ));
                }
                let message = self.db.append(key, peer, id, text, outgoing, extra).await?;
                if outgoing {
                    self.pending
                        .entry((addr, id))
                        .or_insert_with(|| (key.clone(), Vec::new()))
                        .1
                        .push(message.id);
                }
                Notice::Message {
                    key: key.clone(),
                    message,
                }
            }
            Event::Delivered { addr, id } | Event::Timeout { addr, id } => {
                if let Some((key, row, index)) = self.receipts.remove(&(addr, id)) {
                    let message = self
                        .db
                        .delivered_to(
                            &key,
                            row,
                            index,
                            if delivered { "delivered" } else { "failed" },
                            None,
                        )
                        .await?;
                    return Ok(Some(Notice::Revised { key, message }));
                }
                let Some((key, rows)) = self.pending.remove(&(addr, id)) else {
                    return Ok(None);
                };
                for &row in &rows {
                    self.db.finish(row, delivered).await?;
                }
                if rows.len() > 1 {
                    let mut messages = Vec::with_capacity(rows.len());
                    for id in rows {
                        messages.push(self.db.get_message(&key, id).await?);
                    }
                    return Ok(Some(Notice::Revisions { key, messages }));
                }
                let row = rows[0];
                Notice::Receipt {
                    key,
                    id: row,
                    delivered,
                }
            }
            Event::Transfer { item } => {
                // A repeated group download updates the original card. Never let
                // a stale group transfer fall through to direct-message creation.
                if let Some(link) = &item.group_share
                    && item.stage == Stage::Waiting
                {
                    let key = format!("room:{}", link.room);
                    if item.outgoing {
                        let row:i64=sqlx::query_scalar("SELECT m.id FROM messages m JOIN message_context x ON m.id=x.id WHERE m.thread=? AND m.status IS NOT NULL AND json_extract(x.details,'$.id')=? AND x.recalled=0")
                            .bind(&key).bind(&link.post).fetch_one(&self.db.0).await?;
                        let original = self.db.get_message(&key, row).await?;
                        let index = original
                            .details
                            .as_ref()
                            .and_then(|d| {
                                d.deliveries.iter().position(|d| {
                                    d.uid.as_ref() == Some(&item.uid) && d.member.id == link.member
                                })
                            })
                            .ok_or(Error::Missing)?;
                        let message = self
                            .db
                            .delivered_to(&key, row, index, "pending", Some(&item))
                            .await?;
                        self.uploads
                            .insert(item.uid.clone(), (key.clone(), row, index));
                        return Ok(Some(Notice::Revised { key, message }));
                    }
                    let row:i64=sqlx::query_scalar("SELECT m.id FROM messages m JOIN attachments a ON a.message_id=m.id JOIN message_context x ON x.id=m.id WHERE a.uid=? AND m.thread=? AND m.status IS NULL AND json_extract(x.details,'$.id')=? AND json_extract(x.details,'$.author.id')=? AND x.recalled=0")
                        .bind(&item.uid).bind(&key).bind(&link.post).bind(&link.member).fetch_one(&self.db.0).await?;
                    self.db.finish_file(&item).await?;
                    self.transfers.insert(item.uid.clone(), key.clone());
                    // The original record may no longer be in the desktop's recent 100.
                    let message = self.db.get_message(&key, row).await?;
                    return Ok(Some(Notice::Revised { key, message }));
                }
                if let Some((key, row, index)) = self.uploads.get(&item.uid).cloned() {
                    let status = match item.stage {
                        _ if item.interrupted
                            && item.group_share.as_ref().is_some_and(|s| s.durable) =>
                        {
                            "interrupted"
                        }
                        Stage::Completed => "delivered",
                        Stage::Expired | Stage::Cancelled if item.image_sent_without_download() => {
                            "sent"
                        }
                        Stage::Cancelled => "cancelled",
                        Stage::Rejected => "rejected",
                        Stage::Expired | Stage::Failed => "failed",
                        _ => return Ok(Some(Notice::Transfer { key, item })),
                    };
                    self.uploads.remove(&item.uid);
                    let message = self
                        .db
                        .delivered_to(&key, row, index, status, Some(&item))
                        .await?;
                    return Ok(Some(Notice::Revised { key, message }));
                }
                if item.group_share.is_some() && !self.transfers.contains_key(&item.uid) {
                    return Ok(None);
                }
                if self.echo.is_some_and(|a| a != item.addr) {
                    return Ok(None);
                }
                if matches!(item.stage, Stage::Queued | Stage::Waiting)
                    && !self.transfers.contains_key(&item.uid)
                {
                    let (key, peer) = self.live.get(&item.addr).ok_or(Error::NoPeer)?;
                    let uid = item.uid.clone();
                    let kind = if item.folder {
                        "文件夹"
                    } else if item.file.image {
                        "图片"
                    } else {
                        "文件"
                    };
                    let label = format!("[{kind}] {}", item.file.name);
                    let message = self
                        .db
                        .append(
                            key,
                            peer,
                            item.packet,
                            label,
                            item.outgoing,
                            Some(Extra::File(Box::new(item))),
                        )
                        .await?;
                    self.transfers.insert(uid, key.clone());
                    Notice::Message {
                        key: key.clone(),
                        message,
                    }
                } else {
                    // Keep progress in memory. A single Classic image receipt is worth persisting even if the recipient never pulls bytes.
                    if item.stage == Stage::Waiting
                        && item.image_acknowledged
                        && self.transfers.contains_key(&item.uid)
                    {
                        sqlx::query("UPDATE attachments SET data=? WHERE uid=?")
                            .bind(serde_json::to_string(&item)?)
                            .bind(&item.uid)
                            .execute(&self.db.0)
                            .await?;
                    }
                    let key = if matches!(
                        item.stage,
                        Stage::Queued | Stage::Waiting | Stage::Transferring
                    ) {
                        self.transfers
                            .get(&item.uid)
                            .cloned()
                            .ok_or(Error::NoPeer)?
                    } else {
                        let key = self.transfers.remove(&item.uid).ok_or(Error::NoPeer)?;
                        self.db.finish_file(&item).await?;
                        key
                    };
                    Notice::Transfer { key, item }
                }
            }
            Event::Warning { detail } => Notice::Warning { detail },
        }))
    }

    pub async fn finish(self) -> Result<()> {
        for (key, id, index) in self
            .receipts
            .into_values()
            .chain(self.uploads.into_values())
        {
            self.db
                .delivered_to(&key, id, index, "failed", None)
                .await?;
        }
        for (_, rows) in self.pending.into_values() {
            for id in rows {
                self.db.finish(id, false).await?
            }
        }
        Ok(())
    }
}
