//! Translate ordered engine events into committed history updates.
//! The journal is per connection. Its in-memory routes never survive restart.
mod direct;
mod receipts;
mod room;
mod transfers;

use super::{History, Message, Result};
use direct::Direction;
use receipts::{PendingText, Recipient, Route};
use serde::Serialize;
use std::{
    collections::HashMap,
    net::SocketAddrV4,
    time::{SystemTime, UNIX_EPOCH},
};
use utalk_domain::{Client, Event, Peer, Seat, Transfer};

pub const ECHO_KEY: &str = "local:echo";

pub fn peer_key(peer: &Peer) -> Result<String> {
    if (peer.nwt_thread || (peer.discovery_only && peer.user.is_empty() && peer.host.is_empty()))
        && peer.client == Client::Nwt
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
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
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
        #[serde(skip_serializing_if = "Option::is_none")]
        #[cfg_attr(feature = "ts", ts(optional))]
        batch_item: Option<String>,
        delivered: bool,
    },
    Transfer {
        key: String,
        item: Transfer,
    },
    Warning {
        detail: String,
    },
    Resolved {
        detail: String,
    },
    /// A live 内网通 contact shook the window. Kept as a timeline line.
    Shake {
        key: String,
    },
    /// The peer is typing. Not stored.
    Typing {
        key: String,
    },
    /// A 内网通 密聊 message (此条消息不保存). Not stored.
    Secret {
        key: String,
        text: String,
        at: i64,
    },
}

pub struct Journal {
    db: History,
    echo: Option<SocketAddrV4>,
    live: HashMap<SocketAddrV4, (String, Peer)>,
    pending: HashMap<Route, PendingText>,
    // A download can outlive the live peer or its address assignment.
    transfers: HashMap<String, String>,
    receipts: HashMap<Route, Recipient>,
    uploads: HashMap<String, Recipient>,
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
        match event {
            Event::Online { peer } => self.online(peer).await,
            Event::Offline { addr, last_seen } => self.offline(addr, last_seen).await,
            Event::Space(update) => self.room_update(*update).await,
            Event::Incoming {
                addr,
                id,
                text,
                document,
                segment,
            } => {
                self.direct(addr, id, text, document, Direction::Incoming(segment), None)
                    .await
            }
            Event::Replayed {
                addr,
                id,
                text,
                document,
                segment,
                at,
            } => {
                self.direct(
                    addr,
                    id,
                    text,
                    document,
                    Direction::Replayed(segment, at),
                    None,
                )
                .await
            }
            // Shown once by the desktop, never stored or passed to MCP.
            Event::Secret { addr, text } => Ok(self
                .live
                .get(&addr)
                .filter(|_| self.echo.is_none())
                .map(|(key, _)| Notice::Secret {
                    key: key.clone(),
                    text,
                    at: SystemTime::now()
                        .duration_since(UNIX_EPOCH)
                        .unwrap_or_default()
                        .as_millis() as i64,
                })),
            Event::Outgoing {
                addr,
                id,
                text,
                document,
                batch_item,
            } => {
                self.direct(
                    addr,
                    id,
                    text,
                    document,
                    Direction::Outgoing(batch_item),
                    None,
                )
                .await
            }
            Event::Reply {
                addr,
                id,
                text,
                document,
                outgoing,
                quote,
            } => {
                let direction = if outgoing {
                    Direction::Outgoing(None)
                } else {
                    Direction::Incoming(0)
                };
                self.direct(addr, id, text, document, direction, Some(quote))
                    .await
            }
            Event::Delivered { addr, id } => self.receipt((addr, id), true).await,
            Event::Timeout { addr, id } => self.receipt((addr, id), false).await,
            Event::Transfer { item } => self.transfer(item).await,
            Event::Warning { detail } => Ok(Some(Notice::Warning { detail })),
            Event::Resolved { detail } => Ok(Some(Notice::Resolved { detail })),
            // Kept as a timeline line, not a message: no unread, no search.
            Event::Shake { addr } => match self.live.get(&addr).cloned() {
                Some((key, peer)) => {
                    self.db.add_shake(&key, &peer, false).await?;
                    Ok(Some(Notice::Shake { key }))
                }
                None => Ok(None),
            },
            Event::Typing { addr } => Ok(self
                .live
                .get(&addr)
                .map(|(key, _)| Notice::Typing { key: key.clone() })),
        }
    }

    async fn online(&mut self, peer: Peer) -> Result<Option<Notice>> {
        let (key, peer) = match self.echo {
            Some(addr) if peer.addr != addr => return Ok(None),
            Some(_) => (ECHO_KEY.to_owned(), peer),
            None => {
                let peer = self.db.remember_nwt(&peer).await?;
                // A reassigned endpoint must not reveal the previous thread.
                (peer_key(&peer)?, peer)
            }
        };
        self.live.insert(peer.addr, (key.clone(), peer.clone()));
        Ok(Some(Notice::Online { key, peer }))
    }

    async fn offline(&mut self, addr: SocketAddrV4, last_seen: i64) -> Result<Option<Notice>> {
        let Some((key, peer)) = self.live.remove(&addr) else {
            return Ok(None);
        };
        let last_seen =
            (self.echo.is_none() && super::directory::trackable(&peer)).then_some(last_seen);
        // A failed cache update must never leave a closed session online.
        if let Some(at) = last_seen
            && let Err(e) = self.db.seen_until(&peer, at).await
        {
            eprintln!("更新通讯录时间失败 {e}");
        }
        Ok(Some(Notice::Offline { key, last_seen }))
    }
}
