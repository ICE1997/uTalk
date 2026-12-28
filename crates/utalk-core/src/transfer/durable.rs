//! Durable Classic posts. A local group card is journaled before any of
//! its invitations go out. Every dispatch re-enters the live roster gate.
use super::checked::Content;
use super::{CheckedOffer, GroupShare, Stage, Transfer, classic, share};
use crate::nwt_codec::{group, share::Attachment};
use crate::{Action, Addr, Engine, Error, Event, Handle, Result, rooms};
use std::{
    collections::{HashMap, HashSet},
    net::Ipv4Addr,
    time::{SystemTime, UNIX_EPOCH},
};
use tokio::sync::oneshot;
use uuid::Uuid;

pub use utalk_domain::{GroupPlan, GroupTarget};

impl Handle {
    pub async fn invite_group(&self, plan: &GroupPlan, target: GroupTarget) -> Result<()> {
        CheckedOffer::for_invitation(plan)
            .await?
            .send_group(self, target)
            .await
    }

    pub async fn group_endpoint(&self, room: &str, member: &str, folder: bool) -> Result<Addr> {
        let (tx, rx) = oneshot::channel();
        self.request(Action::GroupEndpoint {
            room: room.into(),
            member: member.into(),
            folder,
            reply: tx,
        })
        .await?;
        rx.await.map_err(|_| Error::Closed)
    }
}
impl CheckedOffer {
    /// One verified manifest per dispatch pass. No descriptor is shared
    /// between recipients (try_clone would also share the seek position).
    pub fn into_plan(self) -> GroupPlan {
        GroupPlan {
            tree: self.folder().map(|folder| folder.0.clone()),
            snapshot: self.snapshot,
            addresses: HashMap::new(),
        }
    }

    pub async fn plan_group(
        self,
        h: &Handle,
        post: rooms::Post,
        individual: bool,
        automatic: bool,
    ) -> Result<()> {
        h.request(Action::PlanGroup {
            offer: Box::new((post, self)),
            individual,
            automatic,
        })
        .await
    }
    pub async fn send_group(self, h: &Handle, target: GroupTarget) -> Result<()> {
        h.request(Action::SendGroup(Box::new((target, self)))).await
    }
}

impl Engine {
    pub(crate) fn mark_group_interrupted(&mut self, ids: &HashSet<String>) {
        for a in self.pool.active.values_mut().filter(|a| {
            ids.contains(&a.item.uid)
                && a.item.outgoing
                && a.item.group_share.as_ref().is_some_and(|s| s.durable)
        }) {
            a.item.interrupted = true;
        }
    }
    pub(crate) fn plan_group(
        &mut self,
        mut post: rooms::Post,
        offer: CheckedOffer,
        individual: bool,
        automatic: bool,
    ) -> Result<()> {
        if automatic && !individual {
            return Err(Error::Room("自动补发仅适用于可靠传输"));
        }
        let seat = self
            .groups
            .book
            .seats
            .get(&post.room)
            .cloned()
            .ok_or(Error::Inactive)?;
        if !post.room.starts_with("nwt:")
            || seat.me != self.groups.book.me
            || !seat.native.as_ref().is_some_and(|n| n.synced)
            || seat.state != rooms::State::Active
            || !seat.room.joined(&seat.me)
            || self.security.policy.require_secure
            || !post.text.is_empty()
            || post.reply.is_some()
            || !post.mentions.is_empty()
        {
            return Err(Error::Inactive);
        }
        let meta = match &offer.content {
            Content::Folder(t) => t.meta.clone(),
            Content::File(s) => s.meta.clone(),
        };
        let folder = offer.snapshot.items.is_some();
        let kind = if folder { "文件夹" } else { "文件" };
        post.text = format!("[{kind}] {}", meta.name);
        if !post.valid(&seat.room) {
            return Err(Error::Room("群信息已变化，请重新确认"));
        }
        let mut deliveries = Vec::new();
        let mut addresses = HashMap::new();
        if individual {
            let members: HashSet<_> = seat
                .room
                .members
                .iter()
                .filter(|m| m.joined && m.id != seat.me)
                .map(|m| m.id.as_str())
                .collect();
            if self
                .peers
                .values()
                .any(|(p, _)| p.node.as_deref().is_some_and(|id| members.contains(id)))
            {
                return Err(Error::Room("互通群包含 uTalk 成员，请使用群文件卡片"));
            }
        }
        for (member, session) in self.group_recipients(&post.room)? {
            let available = session.is_some_and(|session| {
                addresses.insert(member.id.clone(), session.addr());
                if individual {
                    self.native_endpoint(session.addr(), &member.id, folder)
                        .is_ok()
                } else {
                    session.file_endpoint(folder).is_ok()
                }
            });
            deliveries.push(rooms::Delivery {
                member: member.clone(),
                individual,
                summary: None,
                route: None,
                uid: Some(Uuid::new_v4().to_string()),
                status: if available { "queued" } else { "offline" }.into(),
            });
        }
        let first = deliveries
            .first()
            .ok_or(Error::Room("没有已加入的收件人"))?;
        let until = if automatic {
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs() as i64
                + 86400
        } else {
            0
        };
        let packet = share::ticket();
        let item = Transfer {
            native_image: None,
            uid: first.uid.clone().unwrap(),
            addr: addresses
                .get(&first.member.id)
                .copied()
                .unwrap_or_else(|| Addr::new(Ipv4Addr::UNSPECIFIED, 0)),
            file: meta,
            folder,
            packet,
            outgoing: true,
            stage: if first.status == "queued" {
                Stage::Queued
            } else {
                Stage::Expired
            },
            done: 0,
            resumed: 0,
            retained: 0,
            bps: 0,
            rate_kib: 0,
            elapsed_ms: 0,
            paused: false,
            interrupted: false,
            outbox_managed: false,
            pushed: false,
            items: offer.snapshot.items.unwrap_or_default() as u64,
            items_done: 0,
            image_acknowledged: false,
            failure: None,
            detail: None,
            path: Some(offer.snapshot.path.clone()),
            classic_document: (!individual).then(|| post.id.clone()),
            group_share: Some(Box::new(GroupShare {
                room: post.room.clone(),
                post: post.id.clone(),
                member: first.member.id.clone(),
                ticket: None,
                repeated: false,
                durable: true,
                auto_until: until,
                plan: Some(Box::new(GroupPlan {
                    tree: offer.folder().map(|folder| folder.0.clone()),
                    snapshot: offer.snapshot,
                    addresses,
                })),
                resume_dir: None,
            })),
        };
        let mut author = seat.room.member(&seat.me).unwrap().clone();
        author.nick = self.cfg.nick.clone();
        (self.emit)(Event::Space(Box::new(rooms::Update::Message {
            seat,
            packet,
            text: post.text,
            details: Box::new(rooms::Details {
                document: None,
                id: post.id,
                author,
                mentions: vec![],
                reply: None,
                deliveries,
            }),
            file: Some(Box::new(item)),
        })));
        Ok(())
    }

    pub(crate) fn send_group(&mut self, target: GroupTarget, offer: CheckedOffer) -> Result<()> {
        let id = Uuid::parse_str(&target.uid).map_err(|_| Error::Inactive)?;
        if target.author != self.groups.book.me
            || !target.room.starts_with("nwt:")
            || !utalk_protocol::valid_id(&target.post)
            || self.pool.active.contains_key(&target.uid)
            || !self.pool.has_capacity(1)
        {
            return Err(Error::Inactive);
        }
        let session = self.share_session(&target.room, &target.member)?;
        let addr = session.addr();
        if target.addr.is_some_and(|a| a != addr) {
            return Err(Error::Identity);
        }
        let folder = offer.snapshot.items.is_some();
        let mut item = if target.individual {
            // Direct queues resolve their own plaintext-only endpoint. A
            // Classic group session by itself never authorizes a direct file.
            match offer.content {
                Content::File(mut source) => {
                    source.uid = id;
                    self.queue_native(
                        addr,
                        target.member.clone(),
                        source,
                        classic::Destination::File,
                    )?
                }
                Content::Folder(tree) => {
                    self.queue_native_folder(addr, target.member.clone(), tree, id)?
                }
            }
        } else {
            let (service, port) = session.file_endpoint(folder)?;
            let (meta, source, tree) = match offer.content {
                Content::File(s) => (s.meta, Some((s.file.into(), s.path)), None),
                Content::Folder(t) => (t.meta.clone(), None, Some(t)),
            };
            let packet = share::ticket();
            let doc = target
                .document
                .as_deref()
                .filter(|d| *d == target.post)
                .ok_or(Error::Inactive)?;
            let share_id = Uuid::new_v4().simple().to_string();
            let card = Attachment {
                id: share_id.clone(),
                name: meta.name.clone(),
                size: meta.size,
                folder,
            };
            // A user-requested resend is a new wire document. Reusing the
            // first ID would be deduplicated before the new ticket is read.
            let frame = if target.repeated {
                group::message(&target.room, packet, card.part())
            } else {
                group::document(&target.room, packet, card.part(), doc)
            };
            service.group(*addr.ip(), &target.member, vec![(Some(packet), frame)])?;
            let mut t = self.invite_with_id(id, addr, packet, meta, source, None);
            if let Some(tree) = tree {
                t = self.mark_folder(t, Some(tree))
            }
            self.attach_share(
                &mut t,
                target.member.clone(),
                port,
                share_id,
                &target.room,
                &target.post,
            );
            t
        };
        self.pool.replay.retain(|a| a.item.uid != item.uid);
        let ticket = item.group_share.take().and_then(|s| s.ticket);
        item.classic_document = target.document;
        item.group_share = Some(Box::new(GroupShare {
            room: target.room.clone(),
            member: target.member.clone(),
            post: target.post,
            ticket,
            repeated: target.repeated,
            durable: true,
            auto_until: target.auto_until,
            plan: None,
            resume_dir: None,
        }));
        let active = self.pool.active.get_mut(&item.uid).unwrap();
        active.snapshot = Some(offer.snapshot);
        active.item = item.clone();
        self.groups
            .files
            .insert(item.uid.clone(), (target.room, target.member));
        (self.emit)(Event::Transfer { item });
        Ok(())
    }
}
