//! Durable room text keeps its original document ID. A retry never publishes
//! another local message and never resolves an empty selection to the room.
use super::*;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct TextIdentity {
    pub addr: Addr,
    pub fingerprint: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
pub struct TextPlan {
    pub seat: Seat,
    pub packet: u64,
    pub text: String,
    pub details: Box<Details>,
    pub automatic: bool,
    pub identities: HashMap<String, TextIdentity>,
}

#[derive(Debug)]
pub struct TextRetry {
    pub claim: String,
    pub member: String,
    pub author: String,
    pub owner: String,
    pub identity: Option<TextIdentity>,
    pub deadline: Option<i64>,
}

#[derive(Clone, Debug, Serialize)]
pub struct TextResult {
    pub claim: String,
    pub identity: TextIdentity,
    pub route: Option<(Addr, u64)>,
}

impl Handle {
    pub async fn post_room_text(&self, post: Post, automatic: bool) -> Result<()> {
        self.space(Command::Text(post, automatic, None)).await
    }

    pub async fn retry_room_text(&self, post: Post, retry: TextRetry) -> Result<()> {
        self.space(Command::Text(post, false, Some(Box::new(retry))))
            .await
    }
}

enum BodyText {
    Classic(Vec<u8>),
    Room,
}

impl Engine {
    fn text_endpoint(&self, seat: &Seat, member: &str) -> Result<TextIdentity> {
        let peer = if seat.native.is_some() {
            // share_peer also returns Offline for ambiguous or blocked peers.
            // Those cases must not silently acquire a reconnect grant.
            let mut seen = self.peers.values().map(|(p, _)| p).filter(|p| {
                p.nwt_uid.as_deref() == Some(member) || p.node.as_deref() == Some(member)
            });
            if let Some(p) = seen.next()
                && (seen.next().is_some()
                    || p.changed
                    || self.security.policy.blocked(p)
                    || self.security.policy.changed(p)
                    || (p.fingerprint.is_some() && p.node.as_deref() != Some(member)))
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
        body: &BodyText,
        post: &Post,
        member: &str,
        addr: Addr,
    ) -> Result<Option<(Addr, u64)>> {
        match body {
            BodyText::Classic(bytes) => {
                self.discovery
                    .native
                    .as_ref()
                    .and_then(|n| n.service(*addr.ip(), member))
                    .ok_or(Error::Offline)?
                    .group(*addr.ip(), member, vec![(None, bytes.clone())])?;
                Ok(None)
            }
            BodyText::Room => {
                let packet = self.control(member, Wire::Post(post.clone())).await?;
                self.messaging
                    .receipts
                    .set_room(addr, packet, (post.room.clone(), member.into()));
                Ok(Some((addr, packet)))
            }
        }
    }

    pub(super) async fn room_text(
        &mut self,
        post: Post,
        automatic: bool,
        retry: Option<Box<TextRetry>>,
    ) -> Result<()> {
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
        let body = if let Some(classic) = &seat.native {
            check(classic.synced && !self.security.policy.require_secure)?;
            let text = post.reply.as_ref().map_or_else(
                || post.text.clone(),
                |q| format!("「{}：{}」\n{}", q.name, q.excerpt, post.text),
            );
            if !crate::nwt_text::valid_text(&text) {
                return Err(Error::Room("原生群文字须为 1 至 4096 字，包含引用"));
            }
            BodyText::Classic(crate::nwt_codec::group::document(
                &post.room,
                packet,
                serde_json::json!({"txt":{"t":"normal","v":text}}),
                &post.id,
            ))
        } else {
            // Validate the wire size even when every recipient is offline.
            self.payload(&seat.me, Wire::Post(post.clone()))?;
            BodyText::Room
        };
        if let Some(r) = retry {
            check(
                r.author == seat.me
                    && r.owner == seat.room.owner
                    && r.member != seat.me
                    && seat.room.joined(&r.member)
                    && valid_id(&r.claim),
            )?;
            let identity = self.text_endpoint(&seat, &r.member)?;
            if r.identity
                .as_ref()
                .is_some_and(|expected| *expected != identity)
            {
                return Err(Error::Identity);
            }
            if let Some(deadline) = r.deadline {
                check(
                    SystemTime::now()
                        .duration_since(UNIX_EPOCH)
                        .map_err(|_| Error::Inactive)?
                        .as_millis()
                        < deadline.max(0) as u128,
                )?;
            }
            let route = self
                .send_room_text(&body, &post, &r.member, identity.addr)
                .await?;
            self.room_event(Update::TextResult(TextResult {
                claim: r.claim,
                identity,
                route,
            }));
            return Ok(());
        }
        let mut author = seat.room.member(&seat.me).ok_or(Error::Inactive)?.clone();
        if seat.native.is_some() {
            author.nick = self.cfg.nick.clone();
        }
        let mut deliveries = Vec::new();
        let mut identities = HashMap::new();
        for m in seat.recipients(None)? {
            let mut delivery = Delivery {
                member: m.clone(),
                status: "offline".into(),
                individual: false,
                summary: None,
                uid: None,
                route: None,
            };
            match self.text_endpoint(&seat, &m.id) {
                Ok(identity) => {
                    let addr = identity.addr;
                    identities.insert(m.id.clone(), identity);
                    match self.send_room_text(&body, &post, &m.id, addr).await {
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
            .find_map(|d| d.route.map(|(_, p)| p))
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
