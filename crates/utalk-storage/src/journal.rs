//! Serialize datagrams into durable desktop events in receive order.
use super::{Error, Extra, History, Message, Result};
use serde::Serialize;
use std::{collections::HashMap, net::SocketAddrV4};
use utalk_core::{Event, Peer, Stage, Transfer};

pub const ECHO_KEY: &str = "local:echo";

pub(crate) fn peer_key(peer: &Peer) -> Result<String> {
    Ok(serde_json::to_string(&(peer.addr, &peer.user, &peer.host))?)
}

#[derive(Clone, Debug, Serialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum Notice {
    Online {
        key: String,
        peer: Peer,
    },
    Offline {
        key: String,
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
    pending: HashMap<(SocketAddrV4, u64), (String, i64)>,
    // A download can outlive the live peer or its address assignment.
    transfers: HashMap<String, String>,
}

impl Journal {
    pub fn new(db: History, echo: Option<SocketAddrV4>) -> Self {
        Self {
            db,
            echo,
            live: HashMap::new(),
            pending: HashMap::new(),
            transfers: HashMap::new(),
        }
    }

    pub async fn push(&mut self, event: Event) -> Result<Option<Notice>> {
        let outgoing = matches!(
            event,
            Event::Outgoing { .. } | Event::Reply { outgoing: true, .. }
        );
        let extra = match &event {
            Event::Reply { quote, .. } => Some(Extra::Quote(quote.clone())),
            _ => None,
        };
        let delivered = matches!(event, Event::Delivered { .. });
        Ok(Some(match event {
            Event::Online { peer } => {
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
            Event::Offline { addr } => {
                let Some((key, _)) = self.live.remove(&addr) else {
                    return Ok(None);
                };
                Notice::Offline { key }
            }
            Event::Reply { addr, id, text, .. }
            | Event::Outgoing { addr, id, text }
            | Event::Incoming { addr, id, text } => {
                if self.echo.is_some_and(|a| a != addr) {
                    return Ok(None);
                }
                let (key, peer) = self.live.get(&addr).ok_or(Error::NoPeer)?;
                let message = self.db.append(key, peer, id, text, outgoing, extra).await?;
                if outgoing {
                    self.pending.insert((addr, id), (key.clone(), message.id));
                }
                Notice::Message {
                    key: key.clone(),
                    message,
                }
            }
            Event::Delivered { addr, id } | Event::Timeout { addr, id } => {
                let Some((key, row)) = self.pending.remove(&(addr, id)) else {
                    return Ok(None);
                };
                self.db.finish(row, delivered).await?;
                Notice::Receipt {
                    key,
                    id: row,
                    delivered,
                }
            }
            Event::Transfer { item } => {
                if self.echo.is_some_and(|a| a != item.addr) {
                    return Ok(None);
                }
                if matches!(item.stage, Stage::Queued | Stage::Waiting)
                    && !self.transfers.contains_key(&item.uid)
                {
                    let (key, peer) = self.live.get(&item.addr).ok_or(Error::NoPeer)?;
                    let uid = item.uid.clone();
                    let kind = if item.file.image { "图片" } else { "文件" };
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
                    // A transfer can report many progress events per second. Persist only terminal states.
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
        for (_, id) in self.pending.into_values() {
            self.db.finish(id, false).await?
        }
        Ok(())
    }
}
