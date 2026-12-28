//! 群文字补发沿用原文档 ID。补发只投递到已认领的成员，不能创建新的本地消息。
use super::{
    Command, Details, Post, Seat, State, TextAttempt, TextIdentity, TextPlan, TextResult,
    TextRetry, Update, Wire, check, classic, publish::offline_delivery, valid_id,
};
use crate::{Addr, Engine, Error, Handle, Result};
use std::{
    collections::HashMap,
    time::{SystemTime, UNIX_EPOCH},
};

impl Handle {
    pub async fn post_room_text(&self, post: Post, automatic: bool) -> Result<()> {
        self.space(Command::Text(post, TextAttempt::First { automatic }))
            .await
    }

    pub async fn retry_room_text(&self, post: Post, retry: TextRetry) -> Result<()> {
        self.space(Command::Text(post, TextAttempt::Retry(Box::new(retry))))
            .await
    }
}

enum TextBody {
    Classic(Vec<u8>),
    Room,
}

impl Engine {
    fn text_endpoint(&self, seat: &Seat, member: &str) -> Result<TextIdentity> {
        let peer = if seat.native.is_some() {
            // share_peer 会将多个匹配地址和被屏蔽的成员都标记为离线。
            // 先排除这些情况，避免为他们自动创建上线补发任务。
            let mut seen = self.peers.values().map(|(peer, _)| peer).filter(|peer| {
                peer.nwt_uid.as_deref() == Some(member) || peer.node.as_deref() == Some(member)
            });
            if let Some(peer) = seen.next()
                && (seen.next().is_some()
                    || peer.changed
                    || self.security.policy.blocked(peer)
                    || self.security.policy.changed(peer)
                    || (peer.fingerprint.is_some() && peer.node.as_deref() != Some(member)))
            {
                return Err(Error::Identity);
            }
            let addr = self.share_peer(&seat.room.id, member)?;
            &self.peers.get(&addr).ok_or(Error::Offline)?.0
        } else {
            &self.endpoint(member)?
        };
        if peer.changed
            || self.security.policy.changed(peer)
            || self.security.policy.blocked(peer)
            || (self.security.policy.require_secure && peer.fingerprint.is_none())
        {
            return Err(Error::Identity);
        }
        Ok(TextIdentity {
            addr: peer.addr,
            fingerprint: peer.fingerprint.clone(),
        })
    }

    async fn send_room_text(
        &mut self,
        body: &TextBody,
        post: &Post,
        member: &str,
        addr: Addr,
    ) -> Result<Option<(Addr, u64)>> {
        match body {
            TextBody::Classic(bytes) => {
                self.discovery
                    .native
                    .as_ref()
                    .and_then(|n| n.service(*addr.ip(), member))
                    .ok_or(Error::Offline)?
                    .group(*addr.ip(), member, vec![(None, bytes.clone())])?;
                Ok(None)
            }
            TextBody::Room => {
                let packet = self.control(member, Wire::Post(post.clone())).await?;
                self.messaging
                    .receipts
                    .set_room(addr, packet, (post.room.clone(), member.into()));
                Ok(Some((addr, packet)))
            }
        }
    }

    pub(super) async fn room_text(&mut self, post: Post, attempt: TextAttempt) -> Result<()> {
        let seat = self
            .groups
            .book
            .seats
            .get(&post.room)
            .cloned()
            .ok_or(Error::Inactive)?;
        check(
            seat.me == self.groups.book.me
                && seat.state == State::Active
                && seat.room.joined(&seat.me)
                && post.valid(&seat.room)
                && seat.native.is_some() == post.room.starts_with("nwt:"),
        )?;
        let packet = classic::classic_packet();

        let body = self.encode_room_text(&seat, &post, packet)?;
        match attempt {
            TextAttempt::Retry(retry) => self.retry_member_text(&seat, &post, &body, *retry).await,
            TextAttempt::First { automatic } => {
                self.publish_room_text(seat, post, body, packet, automatic)
                    .await
            }
        }
    }

    fn encode_room_text(&self, seat: &Seat, post: &Post, packet: u64) -> Result<TextBody> {
        let body = if let Some(classic) = &seat.native {
            check(classic.synced && !self.security.policy.require_secure)?;
            let text = post.reply.as_ref().map_or_else(
                || post.text.clone(),
                |q| format!("「{}：{}」\n{}", q.name, q.excerpt, post.text),
            );
            if !crate::classic::text::valid_text(&text) {
                return Err(Error::Room("原生群文字须为 1 至 4096 字，包含引用"));
            }
            TextBody::Classic(crate::nwt_codec::group::document(
                &post.room,
                packet,
                serde_json::json!({"txt":{"t":"normal","v":text}}),
                &post.id,
            ))
        } else {
            // 即使所有成员都离线，也要先核对信封长度。
            self.payload(&seat.me, Wire::Post(post.clone()))?;
            TextBody::Room
        };

        Ok(body)
    }

    async fn retry_member_text(
        &mut self,
        seat: &Seat,
        post: &Post,
        body: &TextBody,
        retry: TextRetry,
    ) -> Result<()> {
        check(
            retry.author == seat.me
                && retry.owner == seat.room.owner
                && retry.member != seat.me
                && seat.room.joined(&retry.member)
                && valid_id(&retry.claim),
        )?;
        let identity = self.text_endpoint(seat, &retry.member)?;
        if retry
            .identity
            .as_ref()
            .is_some_and(|expected| *expected != identity)
        {
            return Err(Error::Identity);
        }
        if let Some(deadline) = retry.deadline {
            check(
                SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .map_err(|_| Error::Inactive)?
                    .as_millis()
                    < deadline.max(0) as u128,
            )?;
        }
        let route = self
            .send_room_text(body, post, &retry.member, identity.addr)
            .await?;
        self.room_event(Update::TextResult(TextResult {
            claim: retry.claim,
            identity,
            route,
        }));

        Ok(())
    }

    async fn publish_room_text(
        &mut self,
        seat: Seat,
        post: Post,
        body: TextBody,
        packet: u64,
        automatic: bool,
    ) -> Result<()> {
        let mut author = seat.room.member(&seat.me).ok_or(Error::Inactive)?.clone();
        if seat.native.is_some() {
            author.nick = self.cfg.nick.clone();
        }
        let mut deliveries = Vec::new();
        let mut identities = HashMap::new();
        for member in seat.recipients(None)? {
            let mut delivery = offline_delivery(member);
            match self.text_endpoint(&seat, &member.id) {
                Ok(identity) => {
                    let addr = identity.addr;
                    identities.insert(member.id.clone(), identity);
                    match self.send_room_text(&body, &post, &member.id, addr).await {
                        Ok(route) => {
                            delivery.route = route;
                            delivery.status =
                                if route.is_some() { "pending" } else { "sent" }.into();
                        }
                        Err(_) => delivery.status = "failed".into(),
                    }
                }
                Err(Error::Offline) => {}
                Err(_) => delivery.status = "failed".into(),
            }
            deliveries.push(delivery);
        }
        check(!deliveries.is_empty())?;
        let packet = deliveries
            .iter()
            .find_map(|delivery| delivery.route.map(|(_, packet)| packet))
            .unwrap_or(packet);
        self.room_event(Update::Text(Box::new(TextPlan {
            seat,
            packet,
            text: post.text,
            automatic,
            identities,
            details: Box::new(Details {
                document: None,
                id: post.id,
                author,
                mentions: post.mentions,
                reply: post.reply,
                deliveries,
            }),
        })));
        Ok(())
    }
}
