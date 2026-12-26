//! Serialize datagrams into durable desktop events in receive order.
use super::{Error, History, Message, Result};
use serde::Serialize;
use std::{collections::HashMap, net::SocketAddrV4};
use utalk_core::{Event, Peer};

pub const ECHO_KEY: &str = "local:echo";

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
    Warning {
        detail: String,
    },
}

pub struct Journal {
    db: History,
    echo: Option<SocketAddrV4>,
    live: HashMap<SocketAddrV4, (String, Peer)>,
    pending: HashMap<(SocketAddrV4, u64), (String, i64)>,
}

impl Journal {
    pub fn new(db: History, echo: Option<SocketAddrV4>) -> Self {
        Self {
            db,
            echo,
            live: HashMap::new(),
            pending: HashMap::new(),
        }
    }

    pub async fn push(&mut self, event: Event) -> Result<Option<Notice>> {
        let outgoing = matches!(event, Event::Outgoing { .. });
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
                    serde_json::to_string(&(peer.addr, &peer.user, &peer.host))?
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
            Event::Outgoing { addr, id, text } | Event::Incoming { addr, id, text } => {
                if self.echo.is_some_and(|a| a != addr) {
                    return Ok(None);
                }
                let (key, peer) = self.live.get(&addr).ok_or(Error::NoPeer)?;
                let message = self.db.append(key, peer, id, text, outgoing).await?;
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
            Event::Transfer { .. } => return Ok(None),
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
