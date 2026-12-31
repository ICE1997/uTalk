//! 普通 uTalk 群的即时投递与撤回。需要补发记录的纯文字由 text.rs 处理。
use super::{Delivery, Details, GroupFile, Member, Post, State, Update, Wire, check};
use crate::{Addr, Body, Charset, Engine, Error, Folder, Peer, Result, Transfer};
use std::net::Ipv4Addr;

/// What a post carries besides its text.
pub(in crate::rooms) enum Shared {
    File(GroupFile),
    /// Offered to each member on its own; see `Engine::offer_room_folder`.
    Folder(Box<Folder>),
}

impl Engine {
    pub(super) async fn publish(
        &mut self,
        mut post: Post,
        file: Option<Shared>,
        recipients: Option<&[String]>,
    ) -> Result<()> {
        let seat = self.seat(&post.room)?;
        let author = seat.room.member(&seat.me).cloned().ok_or(Error::Offline)?;
        check(seat.state == State::Active && author.joined)?;
        match &file {
            Some(Shared::File(file)) => {
                let name = file
                    .path()
                    .file_name()
                    .and_then(|v| v.to_str())
                    .ok_or(Error::File)?;
                post.text = format!("[{}] {name}", if file.image() { "图片" } else { "文件" });
            }
            Some(Shared::Folder(tree)) => post.text = format!("[文件夹] {}", tree.meta.name),
            None => {}
        }
        check(post.valid(&seat.room))?;
        let folder = matches!(file, Some(Shared::Folder(_)));

        let mut deliveries = vec![];
        let mut first_transfer = None;
        let mut first_packet = None;
        let mut unsupported = 0;
        for member in seat.recipients(recipients)? {
            // 离线成员也要验证信封大小，避免把无效内容误报为离线。
            let wire = if folder {
                Wire::Folder(post.clone())
            } else {
                Wire::Post(post.clone())
            };
            let data = self.payload(&member.id, wire)?;
            let mut delivery = offline_delivery(member);
            if let Ok(peer) = self.endpoint(&member.id) {
                if folder && !(peer.folders && peer.room_folders && peer.fingerprint.is_some()) {
                    unsupported += 1;
                    delivery.status = "failed".into();
                    deliveries.push(delivery);
                    continue;
                }
                match self
                    .deliver_post(peer, &post.room, data, file.as_ref(), &mut delivery)
                    .await
                {
                    Ok(submitted) => {
                        first_packet.get_or_insert(submitted.packet);
                        if first_transfer.is_none() {
                            first_transfer = submitted.transfer.map(Box::new);
                        }
                        delivery.status = "pending".into();
                    }
                    Err(_) => delivery.status = "failed".into(),
                }
            }
            deliveries.push(delivery);
        }
        let packet = first_packet.ok_or(if unsupported > 0 {
            Error::Folder("在线成员的 uTalk 版本不能接收文件夹")
        } else {
            Error::Room("没有可接收的在线群成员，或当前发送队列已满")
        })?;
        let details = Details {
            document: None,
            id: post.id,
            author,
            mentions: post.mentions,
            reply: post.reply,
            deliveries,
        };
        self.room_event(Update::Message {
            seat,
            packet,
            text: post.text,
            details: Box::new(details),
            file: first_transfer,
        });
        Ok(())
    }

    async fn deliver_post(
        &mut self,
        peer: Peer,
        room: &str,
        data: String,
        file: Option<&Shared>,
        delivery: &mut Delivery,
    ) -> Result<Submitted> {
        let addr = peer.addr;
        let scope = (room.to_owned(), delivery.member.id.clone());
        let submitted = if let Some(file) = file {
            let transfer = match file {
                Shared::File(file) => {
                    self.offer(addr, peer.user, peer.host, file.for_member(), Some(data))
                        .await?
                }
                Shared::Folder(tree) => self.offer_room_folder(addr, data, tree).await?,
            };
            self.groups.files.insert(transfer.uid.clone(), scope);
            delivery.uid = Some(transfer.uid.clone());
            Submitted {
                packet: transfer.packet,
                transfer: Some(transfer),
            }
        } else {
            let packet = self
                .send_packet(addr, &Body::Space { data, file: None }, Charset::Utf8)
                .await?;
            self.messaging.receipts.set_room(addr, packet, scope);
            Submitted {
                packet,
                transfer: None,
            }
        };
        delivery.route = Some((addr, submitted.packet));
        Ok(submitted)
    }

    pub(super) async fn send_recall(
        &mut self,
        room: Option<String>,
        target: String,
        peers: Vec<String>,
    ) -> Result<()> {
        let roster = room.as_ref().map(|id| self.seat(id)).transpose()?;
        if let Some(seat) = &roster {
            check(seat.state == State::Active)?;
        }
        // 全员离线时，原消息仅存在于本机。用空地址触发本地撤回，避免向网络发送。
        let mut last_addr =
            (roster.is_some() && peers.is_empty()).then(|| Addr::new(Ipv4Addr::UNSPECIFIED, 0));
        for node in peers {
            if roster.as_ref().is_some_and(|seat| !seat.room.joined(&node)) {
                continue;
            }
            let Ok(peer) = self.endpoint(&node) else {
                continue;
            };
            let recall = Wire::Recall {
                room: room.clone(),
                target: target.clone(),
            };
            if self.control(&node, recall).await.is_ok() {
                last_addr = Some(peer.addr);
            }
        }
        self.room_event(Update::Recall {
            addr: last_addr.ok_or(Error::Offline)?,
            room,
            author: self.groups.book.me.clone(),
            target,
            outgoing: true,
        });
        Ok(())
    }
}

struct Submitted {
    packet: u64,
    transfer: Option<Transfer>,
}

pub(super) fn offline_delivery(member: &Member) -> Delivery {
    Delivery {
        individual: false,
        summary: None,
        member: member.clone(),
        status: "offline".into(),
        uid: None,
        route: None,
    }
}
