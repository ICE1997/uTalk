//! Direct unicast rooms. A single owner versions the roster, including invitations.
//! Installation IDs distinguish endpoints but are not authenticated identities.
mod classic;
mod text;
use super::*;
use crate::transfer::{GroupFile, GroupFiles};
use serde::Deserialize;
use std::path::PathBuf;
pub use text::{TextIdentity, TextPlan, TextResult, TextRetry};
use utalk_protocol::utalk::{Envelope, Wire};
use utalk_protocol::{FileMeta, valid_id};
use uuid::Uuid;

pub fn new_id() -> String {
    Uuid::new_v4().simple().to_string()
}
const INVALID_ROOM: Error = Error::Room("群信息已变更、权限不足或会话无效");
fn check(ok: bool) -> Result<()> {
    if ok { Ok(()) } else { Err(INVALID_ROOM) }
}
use utalk_domain::rooms::label;
pub use utalk_domain::rooms::{
    Delivery, Details, Member, Post, Room, Snippet, State, TransferSummary,
};
pub use utalk_domain::{Classic, Seat};

impl From<utalk_domain::InvalidRecipients> for Error {
    fn from(_: utalk_domain::InvalidRecipients) -> Self {
        INVALID_ROOM
    }
}

#[derive(Default)]
pub struct Book {
    pub me: String,
    pub seats: HashMap<String, Seat>,
}

#[derive(Debug, Clone, Serialize)]
pub enum Update {
    Roster(Seat),
    Text(Box<TextPlan>),
    TextResult(TextResult),
    Message {
        seat: Seat,
        packet: u64,
        text: String,
        details: Box<Details>,
        file: Option<Box<Transfer>>,
    },
    Recall {
        addr: Addr,
        room: Option<String>,
        author: String,
        target: String,
        outgoing: bool,
    },
}

#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "action", rename_all = "camelCase")]
pub enum Edit {
    Save {
        id: String,
        version: u32,
        name: String,
        members: Vec<String>,
        announcement: String,
    },
    Join {
        id: String,
    },
    Leave {
        id: String,
    },
}
#[derive(Clone)]
pub enum Attachment<F = PathBuf> {
    File(F),
    /// Report delivery in this room, but send one resumable 1009 per member.
    /// This must be the sole part, with no accompanying group document.
    MemberFile(F),
    Image(F),
    Folder(Folder),
}
pub enum Inline<F = PathBuf> {
    Text { text: String, mentions: Vec<String> },
    Image(F),
}
pub(super) enum Command {
    Text(Post, bool, Option<Box<TextRetry>>),
    Rich(Post, Vec<Inline<GroupFile>>, Option<Vec<String>>),
    Edit(Edit),
    Send(Post, Option<GroupFile>, Option<Vec<String>>),
    Bundle(Post, Vec<Attachment<GroupFile>>),
    ClassicDirect {
        addr: Addr,
        uid: String,
        target: String,
    },
    Recall {
        room: Option<String>,
        target: String,
        peers: Vec<String>,
    },
}

pub async fn start(
    cfg: Config,
    book: Book,
    emit: impl Fn(Event) + Send + Sync + 'static,
) -> Result<Handle> {
    check(valid_id(&book.me))?;
    launch(cfg, None, Some(book), Services::Standard, emit).await
}
impl Handle {
    async fn space(&self, cmd: Command) -> Result<()> {
        self.request(Action::Space(Box::new(cmd))).await
    }
    pub async fn edit_room(&self, edit: Edit) -> Result<()> {
        self.space(Command::Edit(edit)).await
    }
    pub async fn post_folder(&self, post: Post, tree: Folder) -> Result<()> {
        self.post_bundle(post, vec![Attachment::Folder(tree)]).await
    }
    pub async fn post_rich(&self, post: Post, parts: Vec<Inline>) -> Result<()> {
        self.send_rich(post, parts, None).await
    }
    /// Post one Classic document only to the approved members at post.version.
    pub async fn post_rich_selected(
        &self,
        post: Post,
        parts: Vec<Inline>,
        recipients: Vec<String>,
    ) -> Result<()> {
        self.send_rich(post, parts, Some(recipients)).await
    }
    async fn send_rich(
        &self,
        post: Post,
        parts: Vec<Inline>,
        recipients: Option<Vec<String>>,
    ) -> Result<()> {
        let images = parts
            .iter()
            .filter(|p| matches!(p, Inline::Image(_)))
            .count();
        check(
            post.room.starts_with("nwt:")
                && post.text.is_empty()
                && (2..=33).contains(&parts.len())
                && (1..=16).contains(&images),
        )?;
        let mut files = GroupFiles::new(true, recipients.is_some());
        let mut prepared = Vec::with_capacity(parts.len());
        for part in parts {
            prepared.push(match part {
                Inline::Text { text, mentions } => Inline::Text { text, mentions },
                Inline::Image(path) => Inline::Image(files.prepare(path, true).await?),
            });
        }
        self.space(Command::Rich(post, prepared, recipients)).await
    }
    pub async fn post_bundle(&self, post: Post, files: Vec<Attachment>) -> Result<()> {
        check(
            post.room.starts_with("nwt:")
                && (1..=32).contains(&files.len())
                && files
                    .iter()
                    .filter(|f| matches!(f, Attachment::Image(_)))
                    .count()
                    <= 16,
        )?;
        for file in &files {
            if matches!(file, Attachment::MemberFile(_)) {
                check(
                    files.len() == 1
                        && post.text.is_empty()
                        && post.reply.is_none()
                        && post.mentions.is_empty(),
                )?;
            }
            if let Attachment::Folder(tree) = file {
                tree.verify().await?;
            }
        }
        let mut sources = GroupFiles::new(true, false);
        let mut prepared = Vec::with_capacity(files.len());
        for file in files {
            prepared.push(match file {
                Attachment::Image(path) => Attachment::Image(sources.prepare(path, true).await?),
                Attachment::File(path) => Attachment::File(sources.prepare(path, false).await?),
                Attachment::MemberFile(path) => {
                    Attachment::MemberFile(sources.prepare(path, false).await?)
                }
                Attachment::Folder(tree) => Attachment::Folder(tree),
            });
        }
        self.space(Command::Bundle(post, prepared)).await
    }
    pub async fn post(&self, post: Post, file: Option<(PathBuf, bool)>) -> Result<()> {
        self.send_post(post, file, None).await
    }
    /// Post only to the approved members at post.version. Supply a fresh post.id
    /// on each retry. Classic non-image files use the persistent group job API.
    pub async fn post_selected(
        &self,
        post: Post,
        file: Option<(PathBuf, bool)>,
        recipients: Vec<String>,
    ) -> Result<()> {
        check(!post.room.starts_with("nwt:") || !matches!(file, Some((_, false))))?;
        self.send_post(post, file, Some(recipients)).await
    }
    async fn send_post(
        &self,
        post: Post,
        file: Option<(PathBuf, bool)>,
        recipients: Option<Vec<String>>,
    ) -> Result<()> {
        let prepared = if let Some((path, image)) = file {
            let mut files = GroupFiles::new(post.room.starts_with("nwt:"), recipients.is_some());
            Some(files.prepare(path, image).await?)
        } else {
            None
        };
        self.space(Command::Send(post, prepared, recipients)).await
    }
    pub async fn recall_native(&self, addr: Addr, uid: String, target: String) -> Result<()> {
        self.space(Command::ClassicDirect { addr, uid, target })
            .await
    }
    pub async fn recall(
        &self,
        room: Option<String>,
        target: String,
        peers: Vec<String>,
    ) -> Result<()> {
        self.space(Command::Recall {
            room,
            target,
            peers,
        })
        .await
    }
}

impl Engine {
    fn room_event(&self, event: Update) {
        (self.emit)(Event::Space(Box::new(event)))
    }
    fn remember(&mut self, seat: Seat) {
        // Revoke queued file invitations, active jobs and UDP retries for
        // this room only. Other conversations may use the very same address.
        let revoked = |(room, node): &(String, String)| {
            room == &seat.room.id
                && (seat.state != State::Active
                    || seat.native.as_ref().is_some_and(|n| !n.synced)
                    || !seat.room.joined(node))
        };
        self.pool
            .invalidate_shares(|link| revoked(&(link.room.clone(), link.member.clone())));
        let cancel: HashSet<_> = self
            .groups
            .files
            .iter()
            .filter(|(_, scope)| revoked(scope))
            .map(|(id, _)| id.clone())
            .collect();
        if seat.state == State::Active && seat.native.as_ref().is_some_and(|n| !n.synced) {
            self.mark_group_interrupted(&cancel);
        }
        self.terminate(|t| cancel.contains(&t.uid), Stage::Cancelled);
        self.messaging.receipts.revoke_rooms(revoked, &self.emit);
        self.groups
            .book
            .seats
            .insert(seat.room.id.clone(), seat.clone());
        self.room_event(Update::Roster(seat))
    }
    fn endpoint(&self, node: &str) -> Result<Peer> {
        let mut found = self
            .peers
            .values()
            .filter(|(p, _)| p.node.as_deref() == Some(node));
        let p = found.next().ok_or(Error::Offline)?.0.clone();
        check(
            found.next().is_none()
                && !p.changed
                && p.charset == Charset::Utf8
                && node != self.groups.book.me,
        )?;
        Ok(p)
    }
    fn payload(&self, to: &str, body: Wire) -> Result<String> {
        Ok(Envelope {
            from: self.groups.book.me.clone(),
            to: to.into(),
            body,
        }
        .encode()?)
    }
    async fn control(&mut self, to: &str, body: Wire) -> Result<u64> {
        let peer = self.endpoint(to)?;
        let data = self.payload(to, body)?;
        self.send_packet(peer.addr, &Body::Space { data, file: None }, Charset::Utf8)
            .await
    }
    async fn share(&mut self, seat: Seat, old: Vec<Member>) -> Result<()> {
        let room = &seat.room;
        check(room.valid())?;
        self.payload(&self.groups.book.me, Wire::Roster(room.clone()))?;
        self.remember(seat.clone());
        for m in old.iter().filter(|m| m.id != seat.me) {
            if seat.state == State::Closed || room.member(&m.id).is_none() {
                let _ = self
                    .control(
                        &m.id,
                        Wire::Removed {
                            id: room.id.clone(),
                            version: room.version,
                        },
                    )
                    .await;
            }
        }
        if seat.state == State::Active {
            for m in room.members.iter().filter(|m| m.id != seat.me) {
                let _ = self.control(&m.id, Wire::Roster(room.clone())).await;
            }
        }
        Ok(())
    }
    pub(super) async fn sync_rooms(&mut self, addr: Addr) {
        let Some(id) = self.peers.get(&addr).and_then(|(p, _)| p.node.clone()) else {
            return;
        };
        let mut jobs = vec![];
        for s in self
            .groups
            .book
            .seats
            .values()
            .filter(|s| s.native.is_none())
        {
            if s.me == s.room.owner && s.state == State::Active && s.room.member(&id).is_some() {
                jobs.push(Wire::Roster(s.room.clone()));
            } else if s.room.owner == id {
                match s.state {
                    State::Left => jobs.push(Wire::Leave(s.room.id.clone())),
                    State::Invited | State::Active => jobs.push(Wire::Sync(s.room.id.clone())),
                    _ => {}
                }
            }
        }
        for job in jobs {
            let _ = self.control(&id, job).await;
        }
    }
    fn seat(&self, id: &str) -> Result<Seat> {
        check(valid_id(id))?;
        self.groups
            .book
            .seats
            .get(id)
            .cloned()
            .ok_or(Error::Room("找不到群聊，请重新连接"))
    }
    pub(super) async fn room_command(&mut self, cmd: Command) -> Result<()> {
        let me = self.groups.book.me.clone();
        check(valid_id(&me))?;
        if cmd.classic() {
            return self.classic_command(cmd).await;
        }
        if self.socket.is_none() {
            return Err(Error::Room("仅内网通原生模式不支持 uTalk 群聊"));
        }
        match cmd {
            Command::Text(post, automatic, retry) => self.room_text(post, automatic, retry).await,
            Command::Edit(Edit::Save {
                id,
                version,
                name,
                members,
                announcement,
            }) => {
                let old = if version == 0 {
                    check(!self.groups.book.seats.contains_key(&id) && !members.is_empty())?;
                    vec![]
                } else {
                    let s = self.seat(&id)?;
                    check(
                        s.room.owner == me && s.room.version == version && s.state == State::Active,
                    )?;
                    s.room.members
                };
                if members.len() > 31 {
                    return Err(Error::Room("每群最多 32 人，包含群主"));
                }
                let mut list = vec![Member {
                    id: me.clone(),
                    nick: self.cfg.nick.clone(),
                    joined: true,
                }];
                for id in members {
                    let m = if let Some(m) = old.iter().find(|m| m.id == id) {
                        m.clone()
                    } else {
                        Member {
                            nick: self.endpoint(&id)?.nick,
                            id,
                            joined: false,
                        }
                    };
                    list.push(m);
                }
                let room = Room {
                    id,
                    owner: me.clone(),
                    name: name.trim().into(),
                    members: list,
                    announcement,
                    version: version.checked_add(1).ok_or(Error::Address)?,
                };
                self.share(
                    Seat {
                        native: None,
                        room,
                        me,
                        state: State::Active,
                    },
                    old,
                )
                .await
            }
            Command::Edit(Edit::Join { id }) => {
                let s = self.seat(&id)?;
                check(s.state == State::Invited)?;
                self.control(&s.room.owner, Wire::Join(id))
                    .await
                    .map(|_| ())
            }
            Command::Edit(Edit::Leave { id }) => {
                let mut s = self.seat(&id)?;
                check(matches!(s.state, State::Active | State::Invited))?;
                if s.room.owner == me {
                    s.state = State::Closed;
                    s.room.version = s.room.version.saturating_add(1);
                    let old = s.room.members.clone();
                    self.share(s, old).await
                } else {
                    s.state = State::Left;
                    let _ = self.control(&s.room.owner, Wire::Leave(id)).await;
                    self.remember(s);
                    Ok(())
                }
            }
            Command::ClassicDirect { .. } => Err(Error::Inactive),
            Command::Rich(..) => Err(Error::Room("图文消息仅支持内网通原生群")),
            Command::Bundle(..) => Err(Error::Folder("群文件夹仅支持内网通原生群")),
            Command::Send(post, file, recipients) => {
                self.publish(post, file, recipients.as_deref()).await
            }
            Command::Recall {
                room,
                target,
                peers,
            } => {
                let roster = room.as_ref().map(|id| self.seat(id)).transpose()?;
                if let Some(s) = &roster {
                    check(s.state == State::Active)?;
                }
                // A wholly offline room post exists only on the sender.
                let mut addr = (roster.is_some() && peers.is_empty())
                    .then(|| Addr::new(Ipv4Addr::UNSPECIFIED, 0));
                for node in peers {
                    if roster.as_ref().is_some_and(|s| !s.room.joined(&node)) {
                        continue;
                    }
                    if let Ok(p) = self.endpoint(&node)
                        && self
                            .control(
                                &node,
                                Wire::Recall {
                                    room: room.clone(),
                                    target: target.clone(),
                                },
                            )
                            .await
                            .is_ok()
                    {
                        addr = Some(p.addr)
                    }
                }
                self.room_event(Update::Recall {
                    addr: addr.ok_or(Error::Offline)?,
                    room,
                    author: me,
                    target,
                    outgoing: true,
                });
                Ok(())
            }
        }
    }

    async fn publish(
        &mut self,
        mut post: Post,
        file: Option<GroupFile>,
        recipients: Option<&[String]>,
    ) -> Result<()> {
        let seat = self.seat(&post.room)?;
        let author = seat.room.member(&seat.me).cloned().ok_or(Error::Offline)?;
        check(seat.state == State::Active && author.joined)?;
        if let Some(file) = &file {
            let name = file
                .path()
                .file_name()
                .and_then(|v| v.to_str())
                .ok_or(Error::File)?;
            post.text = format!("[{}] {name}", if file.image() { "图片" } else { "文件" });
        }
        check(post.valid(&seat.room))?;
        let mut deliveries = vec![];
        let mut first = None;
        let mut packet = None;
        for m in seat.recipients(recipients)? {
            let data = self.payload(&m.id, Wire::Post(post.clone()))?;
            let mut d = Delivery {
                individual: false,
                summary: None,
                member: m.clone(),
                status: "offline".into(),
                uid: None,
                route: None,
            };
            if let Ok(peer) = self.endpoint(&m.id) {
                let addr = peer.addr;
                let result = if let Some(file) = &file {
                    self.offer(addr, peer.user, peer.host, file.for_member(), Some(data))
                        .await
                        .map(|t| {
                            let id = t.packet;
                            d.uid = Some(t.uid.clone());
                            if first.is_none() {
                                first = Some(Box::new(t));
                            }
                            id
                        })
                } else {
                    self.send_packet(addr, &Body::Space { data, file: None }, Charset::Utf8)
                        .await
                };
                match result {
                    Ok(id) => {
                        let scope = (seat.room.id.clone(), m.id.clone());
                        if let Some(uid) = &d.uid {
                            self.groups.files.insert(uid.clone(), scope);
                        } else {
                            self.messaging.receipts.set_room(addr, id, scope);
                        }
                        d.route = Some((addr, id));
                        d.status = "pending".into();
                        packet.get_or_insert(id);
                    }
                    Err(_) => d.status = "failed".into(),
                }
            }
            deliveries.push(d);
        }
        let packet = packet.ok_or(Error::Room("没有可接收的在线群成员，或当前发送队列已满"))?;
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
            file: first,
        });
        Ok(())
    }
    async fn on_roster(&mut self, from: &str, room: Room) -> Result<()> {
        let me = &self.groups.book.me;
        check(room.valid() && room.owner == from && room.member(me).is_some())?;
        if let Some(old) = self.groups.book.seats.get(&room.id) {
            check(old.room.owner == from)?;
            if room.version <= old.room.version {
                return Ok(());
            }
            if old.state == State::Left && room.joined(me) {
                return self.control(from, Wire::Leave(room.id)).await.map(|_| ());
            }
            check(old.state != State::Removed || !room.joined(me))?;
        } else {
            check(!room.joined(me) && self.groups.book.seats.len() < 512)?;
        }
        let state = if room.joined(me) {
            State::Active
        } else {
            State::Invited
        };
        self.remember(Seat {
            native: None,
            room,
            me: me.clone(),
            state,
        });
        Ok(())
    }
    async fn membership(&mut self, from: &str, id: String, join: bool) -> Result<()> {
        let mut seat = self.seat(&id)?;
        check(seat.me == seat.room.owner && seat.state == State::Active)?;
        let old = seat.room.members.clone();
        if let Some(m) = seat.room.members.iter_mut().find(|m| m.id == from) {
            if join {
                if m.joined {
                    return self
                        .control(from, Wire::Roster(seat.room))
                        .await
                        .map(|_| ());
                }
                m.joined = true;
            } else {
                seat.room.members.retain(|m| m.id != from);
            }
            seat.room.version = seat.room.version.checked_add(1).ok_or(Error::Address)?;
            self.share(seat, old).await
        } else {
            check(!join)
        }
    }
    async fn apply_space(
        &mut self,
        addr: Addr,
        packet: u64,
        from: &str,
        body: Wire,
        file: Option<FileMeta>,
    ) -> Result<()> {
        check(file.is_none() || matches!(body, Wire::Post(_)))?;
        match body {
            Wire::Roster(room) => self.on_roster(from, room).await,
            Wire::Join(id) => self.membership(from, id, true).await,
            Wire::Leave(id) => self.membership(from, id, false).await,
            Wire::Sync(id) => {
                let s = self.seat(&id)?;
                check(s.room.owner == s.me)?;
                let msg = if s.room.member(from).is_some() && s.state == State::Active {
                    Wire::Roster(s.room)
                } else {
                    Wire::Removed {
                        id,
                        version: s.room.version,
                    }
                };
                self.control(from, msg).await.map(|_| ())
            }
            Wire::Removed { id, version } => {
                let mut s = self.seat(&id)?;
                check(s.room.owner == from)?;
                if version > s.room.version {
                    s.room.version = version;
                    s.state = State::Removed;
                    self.remember(s);
                }
                Ok(())
            }
            Wire::Post(post) => {
                let seat = self.seat(&post.room)?;
                check(
                    seat.state == State::Active && seat.room.joined(from) && post.valid(&seat.room),
                )?;
                let tag = (seat.room.id.clone(), from.to_owned(), post.id.clone());
                if self.groups.seen(&tag) {
                    return Ok(());
                }
                let author = seat.room.member(from).unwrap().clone();
                let mut text = post.text;
                let file = if let Some(f) = file {
                    check(self.pool.can_add(1) && f.size > 0)?;
                    text = format!("[{}] {}", if f.image { "图片" } else { "文件" }, f.name);
                    let item = self.invite(addr, packet, f, None, None);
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
            Wire::Recall { room, target } => {
                if let Some(id) = &room {
                    let s = self.seat(id)?;
                    check(s.state == State::Active && s.room.joined(from) && valid_id(&target))?;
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
    }
    pub(super) async fn receive_space(
        &mut self,
        addr: Addr,
        id: u64,
        data: String,
        file: Option<FileMeta>,
    ) -> Result<()> {
        let env = Envelope::decode(&data).map_err(|_| Error::Address)?;
        check(
            !self.groups.book.me.is_empty()
                && env.to == self.groups.book.me
                && self.endpoint(&env.from)?.addr == addr,
        )?;
        self.peers.touch(addr);
        if self.messaging.is_new(addr, id) {
            check(!self.messaging.full())?;
            self.apply_space(addr, id, &env.from, env.body, file)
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
}
