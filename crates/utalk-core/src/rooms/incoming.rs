//! uTalk 群消息的来源校验、去重与接收。经典版数据由 classic/incoming.rs 解码。
use super::{
    Details, Envelope, Post, State, Update, Wire, check, roster::MembershipChange, valid_id,
};
use crate::{Addr, Body, Charset, Engine, Error, Result};
use utalk_protocol::FileMeta;

impl Engine {
    pub(crate) async fn receive_space(
        &mut self,
        addr: Addr,
        id: u64,
        data: String,
        file: Option<FileMeta>,
    ) -> Result<()> {
        let envelope = Envelope::decode(&data).map_err(|_| Error::Address)?;
        check(
            !self.groups.book.me.is_empty()
                && envelope.to == self.groups.book.me
                && self.endpoint(&envelope.from)?.addr == addr,
        )?;
        self.peers.touch(addr);
        // 处理失败的包允许重试；重复到达的已接收包仍需回复明文确认。
        if self.messaging.is_new(addr, id) {
            check(!self.messaging.full())?;
            self.apply_space(addr, id, &envelope.from, envelope.body, file)
                .await?;
            self.messaging.remember(addr, id);
        }
        if self.peers[&addr].0.fingerprint.is_some() {
            return Ok(());
        }
        let (_, bytes) = self.packet(&Body::Ack(id), Charset::Gbk)?;
        self.ipmsg()?.send_to(&bytes, addr).await?;
        Ok(())
    }

    async fn apply_space(
        &mut self,
        addr: Addr,
        packet: u64,
        from: &str,
        body: Wire,
        file: Option<FileMeta>,
    ) -> Result<()> {
        check(file.is_none() || matches!(body, Wire::Post(_) | Wire::Folder(_)))?;
        match body {
            Wire::Roster(room) => self.on_roster(from, room).await,

            Wire::Join(id) => {
                self.update_membership(from, &id, MembershipChange::Join)
                    .await
            }
            Wire::Leave(id) => {
                self.update_membership(from, &id, MembershipChange::Leave)
                    .await
            }
            Wire::Sync(id) => self.reply_to_sync(from, id).await,
            Wire::Removed { id, version } => self.remove_membership(from, &id, version),
            Wire::Post(post) => self.receive_post(addr, packet, from, post, file, false),
            // Folders only come over a secure channel from a peer that
            // announced them; the pull needs that channel too.
            Wire::Folder(post) => {
                check(
                    file.as_ref().is_some_and(|f| !f.image) && {
                        let peer = &self.peers[&addr].0;
                        peer.fingerprint.is_some() && peer.folders && peer.room_folders
                    },
                )?;
                self.receive_post(addr, packet, from, post, file, true)
            }
            Wire::Recall { room, target } => self.receive_recall(addr, from, room, target),
        }
    }

    fn receive_post(
        &mut self,
        addr: Addr,
        packet: u64,
        from: &str,
        post: Post,
        file: Option<FileMeta>,
        folder: bool,
    ) -> Result<()> {
        let seat = self.seat(&post.room)?;
        check(seat.state == State::Active && seat.room.joined(from) && post.valid(&seat.room))?;
        let tag = (seat.room.id.clone(), from.to_owned(), post.id.clone());
        if self.groups.seen(&tag) {
            return Ok(());
        }
        let author = seat.room.member(from).cloned().ok_or(Error::Offline)?;
        let mut text = post.text;
        let file = if let Some(metadata) = file {
            check(self.pool.can_add(1) && metadata.size > 0)?;
            let kind = match (folder, metadata.image) {
                (true, _) => "文件夹",
                (false, true) => "图片",
                (false, false) => "文件",
            };
            text = format!("[{kind}] {}", metadata.name);
            let mut item = self.invite(addr, packet, metadata, None, None);
            if folder {
                item = self.mark_folder(item, None);
            }
            self.groups
                .files
                .insert(item.uid.clone(), (seat.room.id.clone(), from.to_owned()));
            Some(Box::new(item))
        } else {
            None
        };
        self.groups.remember(tag);
        let details = Details {
            document: None,
            id: post.id,
            author,
            mentions: post.mentions,
            reply: post.reply,
            deliveries: vec![],
        };
        self.room_event(Update::Message {
            seat,
            packet,
            text,
            details: Box::new(details),
            file,
        });
        Ok(())
    }

    fn receive_recall(
        &self,
        addr: Addr,
        from: &str,
        room: Option<String>,
        target: String,
    ) -> Result<()> {
        if let Some(id) = &room {
            let seat = self.seat(id)?;
            check(seat.state == State::Active && seat.room.joined(from) && valid_id(&target))?;
        } else {
            check(target.parse::<u64>().is_ok())?;
        }
        self.room_event(Update::Recall {
            addr,
            room,
            author: from.into(),
            target,
            outgoing: false,
        });
        Ok(())
    }
}
