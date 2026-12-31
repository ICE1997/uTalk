//! 经典版由群主维护群资料和成员表，两者独立计版本。
//! Room.version 只用于拒绝过期的本地操作，不作为任何一个原生协议版本发送。
mod edits;
mod incoming;
mod publish;
mod roster;
mod session;

use super::{Attachment, Command, Edit, Seat, State, Update, check};
use crate::nwt_codec::{self, group};
use crate::{Addr, Client, Engine, Error, Result};
use publish::Content;
use std::net::Ipv4Addr;
use utalk_protocol::valid_id;
use uuid::Uuid;

impl Command {
    pub(super) fn classic(&self) -> bool {
        let id = match self {
            Self::Edit(Edit::Save { id, .. } | Edit::Join { id } | Edit::Leave { id }) => id,
            Self::Rich(post, ..)
            | Self::Send(post, ..)
            | Self::Bundle(post, _)
            | Self::Folder(post, _)
            | Self::Text(post, ..) => &post.room,
            Self::ClassicDirect { .. } => return true,
            Self::Recall { room, .. } => {
                return room.as_ref().is_some_and(|id| id.starts_with("nwt:"));
            }
        };
        id.starts_with("nwt:")
    }
}

pub(super) fn classic_packet() -> u64 {
    (Uuid::new_v4().as_u128() as u64 & ((1 << 61) - 1)) | (1 << 61)
}
fn current(s: &Seat) -> bool {
    s.state == State::Active && s.native.as_ref().is_some_and(|n| n.synced) && s.room.joined(&s.me)
}

impl Engine {
    pub(super) async fn classic_command(&mut self, cmd: Command) -> Result<()> {
        if self.discovery.native.is_none() || self.security.policy.require_secure {
            return Err(Error::Room("内网通原生服务不可用"));
        }
        match cmd {
            Command::Edit(edit) => self.edit_classic(edit),
            Command::Text(post, attempt) => self.room_text(post, attempt).await,
            Command::Send(post, file, recipients) => {
                let files = file
                    .into_iter()
                    .map(|path| {
                        if path.image() {
                            Attachment::Image(path)
                        } else {
                            Attachment::File(path)
                        }
                    })
                    .collect();
                self.publish_classic(post, Content::Cards(files), recipients.as_deref())
            }
            Command::Rich(post, parts, recipients) => {
                self.publish_classic(post, Content::Rich(parts), recipients.as_deref())
            }
            Command::Bundle(post, files) => self.publish_classic(post, Content::Cards(files), None),
            Command::Folder(post, tree) => {
                let card = vec![super::Attachment::Folder(*tree)];
                self.publish_classic(post, Content::Cards(card), None)
            }
            Command::ClassicDirect { addr, uid, target } => self.recall_direct(addr, uid, target),
            Command::Recall {
                room,
                target,
                peers,
            } => self.recall_group(room, target, peers),
        }
    }

    fn classic_seat(&self, id: &str) -> Result<Seat> {
        self.groups
            .book
            .seats
            .get(id)
            .filter(|s| s.native.is_some() && s.me == self.groups.book.me)
            .cloned()
            .ok_or(Error::Room("原生群不存在"))
    }

    fn recall_direct(&mut self, addr: Addr, uid: String, target: String) -> Result<()> {
        check(valid_id(&target) && valid_id(&uid))?;
        let peer = &self.peers.get(&addr).ok_or(Error::Offline)?.0;
        if !peer.native_chat
            || peer.client != Client::Nwt
            || peer.nwt_uid.as_ref() != Some(&uid)
            || peer.fingerprint.is_some()
            || peer.changed
            || self.security.policy.changed(peer)
            || self.security.policy.blocked(peer)
        {
            return Err(Error::Identity);
        }
        let service = self
            .discovery
            .native
            .as_ref()
            .and_then(|n| n.service(*addr.ip(), &uid))
            .ok_or(Error::Offline)?;
        let bytes = nwt_codec::message(classic_packet(), nwt_codec::retrieve(&target));
        service.send(*addr.ip(), &uid, None, false, bytes)?;
        self.withdraw_direct(addr, &uid, &target, true);
        self.room_event(Update::Recall {
            addr,
            room: None,
            author: format!("nwt:{uid}"),
            target,
            outgoing: true,
        });
        Ok(())
    }

    fn recall_group(
        &mut self,
        room: Option<String>,
        target: String,
        peers: Vec<String>,
    ) -> Result<()> {
        let seat = self.classic_seat(room.as_deref().ok_or(Error::Inactive)?)?;
        check(current(&seat) && valid_id(&target))?;
        let bytes = group::message(
            &seat.room.id,
            classic_packet(),
            nwt_codec::retrieve(&target),
        );
        let mut sent = peers
            .is_empty()
            .then(|| Addr::new(Ipv4Addr::UNSPECIFIED, 0));
        for uid in peers {
            if uid != seat.me
                && seat.room.joined(&uid)
                && let Ok(addr) = self.group_send(&uid, bytes.clone())
            {
                sent = Some(addr);
            }
        }
        let addr = sent.ok_or(Error::Offline)?;
        self.withdraw_classic(&seat.room.id, &seat.me, &target, true);
        self.room_event(Update::Recall {
            addr,
            room,
            author: seat.me,
            target,
            outgoing: true,
        });
        Ok(())
    }
}
