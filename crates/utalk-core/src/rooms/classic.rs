//! Classic groups have an authoritative owner and two independent wire versions.
//! Room.version is a local revision for stale UI commands, never a wire version.
use super::*;
mod rich;
use crate::nwt_codec::{
    Part,
    group::{self, Body, Frame, Info},
};
use crate::nwt_text::valid_text;

impl Book {
    pub(crate) fn reset_native(mut self) -> Self {
        for seat in self.seats.values_mut() {
            if let Some(n) = seat.native.as_mut() {
                n.synced = seat.me == seat.room.owner && seat.state == State::Active;
                n.requested = false;
            }
        }
        self
    }
    fn has_space(&self) -> bool {
        self.seats
            .values()
            .filter(|s| s.native.is_some() && matches!(s.state, State::Invited | State::Active))
            .count()
            < 128
    }
}
impl Command {
    pub(super) fn classic(&self) -> bool {
        let id = match self {
            Self::Edit(Edit::Save { id, .. } | Edit::Join { id } | Edit::Leave { id }) => id,
            Self::Rich(post, ..)
            | Self::Send(post, ..)
            | Self::Bundle(post, _)
            | Self::Text(post, ..) => &post.room,
            Self::ClassicDirect { .. } => return true,
            Self::Recall { room, .. } => {
                return room.as_ref().is_some_and(|id| id.starts_with("nwt:"));
            }
        };
        id.starts_with("nwt:")
    }
}

// Classic 3.4 sends @names as normal text. Only unambiguous, delimited
// names are actionable. A disambiguating suffix matches the desktop picker.
fn mentioned(room: &Room, text: &str) -> Vec<String> {
    let text = text
        .split_once('\n')
        .filter(|(line, _)| {
            line.starts_with('「')
                && line.trim_end_matches('\r').ends_with('」')
                && line.contains('：')
        })
        .map_or(text, |(_, body)| body);
    let mut ids = Vec::new();
    let boundary = |c: char| c.is_whitespace() || "，。！？、,!?：:；;（）()".contains(c);
    for (start, _) in text.match_indices('@') {
        if text[..start]
            .chars()
            .next_back()
            .is_some_and(|c| !boundary(c))
        {
            continue;
        }
        let rest = &text[start + 1..];
        let mut matches = room
            .members
            .iter()
            .filter(|m| m.joined && !m.nick.is_empty())
            .filter_map(|m| {
                let after = rest.strip_prefix(&m.nick)?;
                if let Some(suffix) = after.strip_prefix('·') {
                    let short = m.id.get(m.id.len().checked_sub(5)?..)?;
                    let tail = suffix.strip_prefix(short)?;
                    if tail.chars().next().is_none_or(boundary) {
                        return Some((m, m.nick.len() + 7));
                    }
                }
                after
                    .chars()
                    .next()
                    .is_none_or(boundary)
                    .then_some((m, m.nick.len()))
            })
            .collect::<Vec<_>>();
        matches.sort_by_key(|(_, n)| std::cmp::Reverse(*n));
        if let Some((m, n)) = matches.first()
            && matches.get(1).is_none_or(|(_, next)| next != n)
            && !ids.contains(&m.id)
        {
            ids.push(m.id.clone());
        }
        if ids.len() == 32 {
            break;
        }
    }
    ids
}
pub(super) fn classic_packet() -> u64 {
    (Uuid::new_v4().as_u128() as u64 & ((1 << 61) - 1)) | (1 << 61)
}
fn current(s: &Seat) -> bool {
    s.state == State::Active && s.native.as_ref().is_some_and(|n| n.synced) && s.room.joined(&s.me)
}
fn follows_owner(s: &Seat) -> bool {
    s.state == State::Active && s.room.owner != s.me && s.native.is_some()
}
const RECHECK: Duration = Duration::from_secs(180);
fn roster_delay(attempt: u8) -> Duration {
    Duration::from_secs((5u64 << attempt.min(4)).min(60))
}
#[test]
fn retry_delay_is_bounded() {
    assert_eq!(
        [0, 1, 2, 3, 4, 255].map(|n| roster_delay(n).as_secs()),
        [5, 10, 20, 40, 60, 60]
    );
}
fn revise(s: &mut Seat) {
    s.room.version = s.room.version.saturating_add(1);
}
fn change_members(s: &mut Seat) {
    let versions = s.native.as_mut().unwrap();
    versions.info_version = versions.info_version.saturating_add(1);
    versions.user_version = versions.user_version.saturating_add(1);
}
fn update_members(seat: &mut Seat, info: Info, code: u32) -> Option<()> {
    let state = seat.native.as_mut()?;
    if seat.room.owner != info.owner || seat.me == info.owner {
        return None;
    }
    let newer_info = info.info_version > state.info_version || seat.room.version == 0;
    if newer_info {
        seat.room.name = info.name;
        seat.room.announcement = info.announcement;
        state.info_version = info.info_version;
    }
    if let Some(mut members) = info.users {
        if info.user_version < state.min_user_version
            || state.confirmed && info.user_version < state.user_version
        {
            // Owner metadata and user lists carry independent revisions. A
            // delayed list must not roll back members or discard a new notice.
            return newer_info.then_some(());
        }
        members.sort_by(|a, b| a.id.cmp(&b.id));
        if state.confirmed
            && info.user_version == state.user_version
            && members != seat.room.members
        {
            return None;
        }
        if !members.iter().any(|m| m.id == seat.me) {
            if seat.state != State::Active || !state.confirmed {
                return None;
            }
            seat.state = State::Removed;
            members.clear();
        }
        seat.room.members = members;
        state.confirmed = true;
        state.user_version = info.user_version;
        state.requested = false;
        state.synced = matches!(seat.state, State::Active | State::Invited);
    } else {
        if code == 3000 {
            state.explicit = true;
        }
        if info.user_version > state.user_version {
            state.synced = false;
        }
    }
    state.min_user_version = state.min_user_version.max(info.user_version);
    Some(())
}

// A Classic roster has a single UID namespace. Even a peer which cannot
// currently receive a file must count when detecting duplicate claims.
fn claims(peer: &Peer) -> impl Iterator<Item = &str> {
    let classic = peer.nwt_uid.as_deref();
    let node = peer.node.as_deref().filter(|id| Some(*id) != classic);
    classic.into_iter().chain(node)
}

fn unique_claim<'a>(peers: impl Iterator<Item = &'a Peer>, uid: &str) -> Option<&'a Peer> {
    let mut matches = peers.filter(|peer| claims(peer).any(|id| id == uid));
    let peer = matches.next()?;
    matches.next().is_none().then_some(peer)
}

fn index_claims<'a>(peers: impl Iterator<Item = &'a Peer>) -> HashMap<&'a str, Option<&'a Peer>> {
    let mut by_uid = HashMap::new();
    for peer in peers {
        for uid in claims(peer) {
            by_uid
                .entry(uid)
                .and_modify(|p| *p = None)
                .or_insert(Some(peer));
        }
    }
    by_uid
}

/// A borrow of the actor's current session. Neither a group plan nor the
/// journal can retain this proof across requests.
pub(crate) struct GroupSession<'a> {
    peer: &'a Peer,
    service: &'a nwt_directory::Worker,
}

impl<'a> GroupSession<'a> {
    pub(crate) fn addr(&self) -> Addr {
        self.peer.addr
    }

    pub(crate) fn file_endpoint(&self, folder: bool) -> Result<(&'a nwt_directory::Worker, u16)> {
        let port = group_port(self.peer, folder).ok_or(Error::Offline)?;
        Ok((self.service, port))
    }
}

// Only used with a peer validated for Classic groups. A dual-protocol
// installation must never fall back to plaintext direct capabilities.
fn group_port(peer: &Peer, folder: bool) -> Option<u16> {
    match (peer.fingerprint.is_some(), folder) {
        (true, true) => peer.native_info.group_folder_port,
        (true, false) => peer.native_info.group_port,
        (false, true) => peer.native_info.folder_port,
        (false, false) => peer.native_file_port,
    }
}

impl Engine {
    pub(crate) fn share_peer(&self, room: &str, member: &str) -> Result<Addr> {
        Ok(self.share_session(room, member)?.addr())
    }

    pub(crate) fn share_session(&self, room: &str, member: &str) -> Result<GroupSession<'_>> {
        let seat = self.rooms.seats.get(room).ok_or(Error::Inactive)?;
        check(current(seat) && seat.room.joined(member))?;
        self.group_session(member).ok_or(Error::Offline)
    }

    // Preflight is the only operation that needs every joined recipient.
    // Index claims once for this pass, then check the same live session and
    // policy gates used by each subsequent, independent send.
    pub(crate) fn group_recipients(
        &self,
        room: &str,
    ) -> Result<impl Iterator<Item = (&Member, Option<GroupSession<'_>>)>> {
        let seat = self.rooms.seats.get(room).ok_or(Error::Inactive)?;
        check(current(seat))?;
        let index = index_claims(self.peers.values().map(|(peer, _)| peer));
        Ok(seat
            .room
            .members
            .iter()
            .filter(|member| member.joined && member.id != seat.me)
            .map(move |member| {
                let session = index
                    .get(member.id.as_str())
                    .copied()
                    .flatten()
                    .and_then(|peer| self.live_group_session(&member.id, peer));
                (member, session)
            }))
    }

    pub(crate) fn group_peer(&self, uid: &str) -> Option<&Peer> {
        self.group_session(uid).map(|session| session.peer)
    }

    pub(crate) fn group_session(&self, uid: &str) -> Option<GroupSession<'_>> {
        let peer = unique_claim(self.peers.values().map(|(peer, _)| peer), uid)?;
        self.live_group_session(uid, peer)
    }

    fn live_group_session<'a>(&'a self, uid: &str, peer: &'a Peer) -> Option<GroupSession<'a>> {
        if self.policy.require_secure
            || uid == self.rooms.me
            || peer.classic_group_uid() != Some(uid)
            || peer.changed
            || self.policy.blocked(peer)
            || self.policy.changed(peer)
        {
            return None;
        }
        let service = self.native.as_ref()?.service(*peer.addr.ip(), uid)?;
        Some(GroupSession { peer, service })
    }

    fn group_send(&self, uid: &str, data: Vec<u8>) -> Result<()> {
        let session = self.group_session(uid).ok_or(Error::Offline)?;
        session
            .service
            .send(*session.addr().ip(), uid, None, false, data)
    }
    fn push_group(&self, seat: &Seat, members_changed: bool) {
        let roster = group::roster(if members_changed { 3003 } else { 3002 }, seat);
        let invite = group::roster(3000, seat);
        for m in seat.room.members.iter().filter(|m| m.id != seat.me) {
            let _ = self.group_send(
                &m.id,
                if m.joined {
                    roster.clone()
                } else {
                    invite.clone()
                },
            );
        }
    }
    // A 3007 response includes both member and info revisions. Recheck them
    // after resume/manual refresh, even for groups already marked as synced.
    pub(crate) fn refresh_rosters(&mut self) {
        let now = Instant::now();
        for s in self.rooms.seats.values().filter(|s| follows_owner(s)) {
            self.roster_retry.insert(s.room.id.clone(), (now, 0));
        }
    }
    // Attempt 0 is a regular recheck. Nonzero attempts are missing-list
    // retries and resume the longer interval once a full list arrives.
    pub(crate) fn retry_rosters(&mut self, now: Instant) {
        self.roster_retry
            .retain(|id, _| self.rooms.seats.get(id).is_some_and(follows_owner));
        for s in self
            .rooms
            .seats
            .values()
            .filter(|s| follows_owner(s) && current(s))
        {
            if self
                .roster_retry
                .get(&s.room.id)
                .is_none_or(|(_, n)| *n > 0)
            {
                self.roster_retry
                    .insert(s.room.id.clone(), (now + RECHECK, 0));
            }
        }
        let due: Vec<_> = self
            .rooms
            .seats
            .values()
            .filter(|s| {
                follows_owner(s)
                    && self
                        .roster_retry
                        .get(&s.room.id)
                        .is_none_or(|(at, _)| *at <= now)
                    && self.group_peer(&s.room.owner).is_some()
            })
            .take(4)
            .cloned()
            .collect();
        for mut s in due {
            if !current(&s) {
                self.diagnostics.record(Signal::RosterRetry);
            }
            self.query_group(&mut s);
            if let Some(stored) = self.rooms.seats.get_mut(&s.room.id) {
                // Preserve a previously issued request even if the send queue
                // is temporarily full and the earlier reply is still in flight.
                stored.native.as_mut().unwrap().requested |= s.native.unwrap().requested;
            }
        }
    }
    fn query_group(&mut self, s: &mut Seat) {
        let id = &s.room.id;
        let tries = self.roster_retry.get(id).map_or(0, |(_, n)| *n);
        let sent = self
            .group_send(&s.room.owner, group::signal(3006, &s.room.id))
            .is_ok();
        let (delay, next) = if current(s) {
            (if sent { RECHECK } else { roster_delay(0) }, 0)
        } else {
            (roster_delay(tries), tries.saturating_add(1))
        };
        self.roster_retry
            .insert(id.clone(), (Instant::now() + delay, next));
        s.native.as_mut().unwrap().requested = sent;
    }
    pub(crate) fn classic_connected(&mut self, uid: &str) {
        let seats: Vec<_> = self
            .rooms
            .seats
            .values()
            .filter(|s| {
                s.native.is_some()
                    && (s.room.owner == uid || s.room.owner == s.me && s.room.member(uid).is_some())
            })
            .cloned()
            .collect();
        for mut s in seats {
            if s.room.owner == s.me {
                let data = match s.state {
                    State::Active => {
                        group::roster(if s.room.joined(uid) { 3003 } else { 3000 }, &s)
                    }
                    State::Closed => group::signal(3008, &s.room.id),
                    _ => continue,
                };
                let _ = self.group_send(uid, data);
            } else if s.state == State::Active {
                let n = s.native.as_ref().unwrap();
                if n.explicit && !n.confirmed {
                    let _ = self.group_send(uid, group::response(&s.room.id, &self.cfg.nick, true));
                }
                self.query_group(&mut s);
                self.remember(s);
            } else if s.state == State::Left {
                let _ = self.group_send(uid, group::signal(3009, &s.room.id));
            }
        }
    }
    pub(crate) fn classic_lost(&mut self, addr: Option<Addr>) {
        let uid = addr.and_then(|a| {
            let peer = &self.peers.get(&a)?.0;
            peer.nwt_uid.clone().or_else(|| peer.node.clone())
        });
        let mut updates = Vec::new();
        for s in self.rooms.seats.values_mut() {
            if s.room.owner != s.me
                && (addr.is_none() || uid.as_ref() == Some(&s.room.owner))
                && let Some(n) = s.native.as_mut()
                && (n.synced || n.requested)
            {
                n.synced = false;
                n.requested = false;
                revise(s);
                updates.push(s.clone());
            }
        }
        for s in updates {
            self.remember(s)
        }
    }

    pub(super) async fn classic_command(&mut self, cmd: Command) -> Result<()> {
        if self.native.is_none() || self.policy.require_secure {
            return Err(Error::Room("内网通原生服务不可用"));
        }
        let me = self.rooms.me.clone();
        match cmd {
            Command::Edit(Edit::Save {
                id,
                version,
                name,
                members,
                announcement,
            }) => {
                check(
                    id.strip_prefix("nwt:")
                        .is_some_and(|v| valid_id(v) && v != "0".repeat(32))
                        && label(name.trim(), 32)
                        && announcement.chars().count() <= 240
                        && !announcement.contains('\0'),
                )?;
                if members.len() > 31 {
                    return Err(Error::Room("每群最多 32 人，包含群主"));
                }
                let mut s = if version == 0 {
                    check(
                        !members.is_empty()
                            && !self.rooms.seats.contains_key(&id)
                            && self.rooms.has_space(),
                    )?;
                    Seat {
                        me: me.clone(),
                        state: State::Active,
                        native: Some(Classic {
                            confirmed: true,
                            synced: true,
                            ..Default::default()
                        }),
                        room: Room {
                            id: id.clone(),
                            owner: me.clone(),
                            version,
                            name: String::new(),
                            announcement: String::new(),
                            members: vec![],
                        },
                    }
                } else {
                    let s = self.classic_seat(&id)?;
                    check(current(&s) && s.room.owner == me && s.room.version == version)?;
                    s
                };
                let mut next = vec![Member {
                    id: me.clone(),
                    nick: self.cfg.nick.clone(),
                    joined: true,
                }];
                for uid in members {
                    check(valid_id(&uid) && !next.iter().any(|m| m.id == uid))?;
                    next.push(if let Some(old) = s.room.member(&uid) {
                        old.clone()
                    } else {
                        let peer = self
                            .group_peer(&uid)
                            .ok_or(Error::Room("成员已离线或未声明原生群聊能力"))?;
                        Member {
                            nick: peer.nick.clone(),
                            id: uid,
                            joined: false,
                        }
                    });
                }
                for old in s
                    .room
                    .members
                    .iter()
                    .filter(|m| !next.iter().any(|v| m.id == v.id))
                {
                    let _ = self.group_send(&old.id, group::signal(3010, &id));
                }
                let membership_changed = s.room.members != next;
                s.room.members = next;
                s.room.name = name.trim().into();
                s.room.announcement = announcement;
                revise(&mut s);
                if membership_changed {
                    change_members(&mut s)
                } else {
                    let n = s.native.as_mut().unwrap();
                    n.info_version = n.info_version.saturating_add(1)
                }
                self.push_group(&s, membership_changed);
                self.remember(s);
            }
            Command::Edit(Edit::Join { id }) => {
                let mut s = self.classic_seat(&id)?;
                check(
                    s.state == State::Invited
                        || s.state == State::Active && !current(&s) && s.room.owner != s.me,
                )?;
                let n = s.native.as_ref().unwrap();
                if n.explicit && (!n.confirmed || s.state == State::Invited) {
                    self.group_send(&s.room.owner, group::response(&id, &self.cfg.nick, true))?
                }
                // An unsolicited full roster already contains both the owner and
                // this device. Consent is still required, another reply isn't.
                if !n.synced || !n.confirmed {
                    self.query_group(&mut s);
                    if !s.native.as_ref().unwrap().requested {
                        return Err(Error::Room("请等待群主上线后再同步成员"));
                    }
                }
                s.state = State::Active;
                revise(&mut s);
                self.remember(s);
            }
            Command::Edit(Edit::Leave { id }) => {
                let mut s = self.classic_seat(&id)?;
                check(matches!(s.state, State::Invited | State::Active))?;
                if s.room.owner == me {
                    for m in &s.room.members {
                        let _ = self.group_send(&m.id, group::signal(3008, &id));
                    }
                    s.state = State::Closed;
                } else {
                    let n = s.native.as_ref().unwrap();
                    let data = if s.state == State::Invited && n.explicit {
                        group::response(&id, &self.cfg.nick, false)
                    } else {
                        group::signal(3009, &id)
                    };
                    let _ = self.group_send(&s.room.owner, data);
                    s.state = State::Left;
                    s.room.members.clear();
                }
                s.native.as_mut().unwrap().synced = false;
                revise(&mut s);
                self.remember(s);
            }
            Command::Text(post, automatic, retry) => {
                return self.room_text(post, automatic, retry).await;
            }
            Command::Send(post, file, recipients) => {
                let files = file
                    .into_iter()
                    .map(|(p, image)| {
                        if image {
                            Attachment::Image(p)
                        } else {
                            Attachment::File(p)
                        }
                    })
                    .collect();
                return self
                    .publish_classic(post, files, recipients.as_deref())
                    .await;
            }
            Command::Rich(post, parts, recipients) => {
                return self.publish_rich(post, parts, recipients.as_deref()).await;
            }
            Command::Bundle(post, files) => return self.publish_classic(post, files, None).await,
            Command::ClassicDirect { addr, uid, target } => {
                check(valid_id(&target) && valid_id(&uid))?;
                let peer = &self.peers.get(&addr).ok_or(Error::Offline)?.0;
                if !peer.native_chat
                    || peer.client != Client::Nwt
                    || peer.nwt_uid.as_ref() != Some(&uid)
                    || peer.fingerprint.is_some()
                    || peer.changed
                    || self.policy.changed(peer)
                    || self.policy.blocked(peer)
                {
                    return Err(Error::Identity);
                }
                let service = self
                    .native
                    .as_ref()
                    .and_then(|n| n.service(*addr.ip(), &uid))
                    .ok_or(Error::Offline)?;
                let bytes = crate::nwt_codec::message(
                    classic_packet(),
                    crate::nwt_codec::retrieve(&target),
                );
                service.send(*addr.ip(), &uid, None, false, bytes)?;
                self.withdraw_direct(addr, &uid, &target, true);
                self.room_event(Update::Recall {
                    addr,
                    room: None,
                    author: format!("nwt:{uid}"),
                    target,
                    outgoing: true,
                });
            }
            Command::Recall {
                room,
                target,
                peers,
            } => {
                let seat = self.classic_seat(room.as_deref().ok_or(Error::Inactive)?)?;
                check(current(&seat) && valid_id(&target))?;
                let bytes = group::message(
                    &seat.room.id,
                    classic_packet(),
                    crate::nwt_codec::retrieve(&target),
                );
                let mut sent = peers
                    .is_empty()
                    .then(|| Addr::new(Ipv4Addr::UNSPECIFIED, 0));
                for uid in peers {
                    if uid != seat.me
                        && seat.room.joined(&uid)
                        && let Some(p) = self.group_peer(&uid)
                        && self.group_send(&uid, bytes.clone()).is_ok()
                    {
                        sent = Some(p.addr);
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
            }
        }
        Ok(())
    }
    fn classic_seat(&self, id: &str) -> Result<Seat> {
        self.rooms
            .seats
            .get(id)
            .filter(|s| s.native.is_some() && s.me == self.rooms.me)
            .cloned()
            .ok_or(Error::Room("原生群不存在"))
    }

    pub(crate) fn classic_receive(&mut self, uid: &str, frame: Frame) {
        let Some(peer) = self.group_peer(uid).cloned() else {
            return;
        };
        let Frame { id, code, body } = frame;
        let old = self.classic_seat(&id).ok();
        let me = self.rooms.me.clone();
        if !valid_id(&me) {
            return;
        }
        let mut s = match body {
            Body::Update(info) => {
                if info.owner != uid {
                    return;
                }
                let mut seat = if let Some(s) = old
                    .as_ref()
                    .filter(|s| matches!(s.state, State::Invited | State::Active))
                {
                    if s.room.owner != uid
                        || (code == 3007 && !s.native.as_ref().unwrap().requested)
                    {
                        return;
                    }
                    s.clone()
                } else {
                    if !matches!(code, 3000 | 3003)
                        || !self.rooms.has_space()
                        || old.as_ref().is_some_and(|s| {
                            s.room.owner != uid
                                || s.state == State::Closed
                                || code == 3003
                                    && info.user_version <= s.native.as_ref().unwrap().user_version
                        })
                    {
                        return;
                    }
                    Seat {
                        me: me.clone(),
                        state: State::Invited,
                        native: Some(Classic::default()),
                        room: Room {
                            id: id.clone(),
                            owner: uid.into(),
                            version: 0,
                            name: String::new(),
                            announcement: String::new(),
                            members: vec![Member {
                                id: uid.into(),
                                nick: peer.nick.clone(),
                                joined: true,
                            }],
                        },
                    }
                };
                if code == 3000 && seat.state == State::Active && current(&seat) {
                    if seat.native.as_ref().unwrap().explicit {
                        let _ = self.group_send(uid, group::response(&id, &self.cfg.nick, true));
                    }
                    return;
                }
                if update_members(&mut seat, info, code).is_none() {
                    return;
                }
                if seat.state == State::Active && !current(&seat) {
                    if code == 3000 {
                        let _ = self.group_send(uid, group::response(&id, &self.cfg.nick, true));
                    }
                    self.query_group(&mut seat);
                }
                if let Some(mut prev) = old {
                    // A matched reply can clear an in-flight request without
                    // changing the room. Keep that bit private and don't bump
                    // the local revision or invalidate drafts on a no-op.
                    let requested = seat.native.as_ref().unwrap().requested;
                    prev.native.as_mut().unwrap().requested = requested;
                    if seat.room == prev.room
                        && seat.state == prev.state
                        && seat.native == prev.native
                    {
                        self.rooms.seats.insert(id, seat);
                        return;
                    }
                    seat.room.version = prev.room.version;
                }
                seat
            }
            Body::Request => {
                if let Some(s) = old
                    && s.room.owner == me
                {
                    if current(&s) && s.room.joined(uid) {
                        let _ = self.group_send(uid, group::roster(code + 1, &s));
                    } else if s.state == State::Closed || s.room.member(uid).is_none() {
                        let _ = self.group_send(uid, group::removed(&id, code + 1));
                    }
                }
                return;
            }
            Body::Response(_) | Body::Exit => {
                let Some(mut s) = old.filter(|s| s.room.owner == me && current(s)) else {
                    return;
                };
                let Some(member) = s.room.member(uid) else {
                    return;
                };
                if matches!(body, Body::Response(_)) && member.joined {
                    return;
                }
                if body == Body::Response(true) {
                    let m = s.room.members.iter_mut().find(|m| m.id == uid).unwrap();
                    m.joined = true;
                    m.nick = peer.nick;
                } else {
                    s.room.members.retain(|m| m.id != uid);
                }
                change_members(&mut s);
                self.push_group(&s, true);
                s
            }
            Body::Dismiss | Body::Removed => {
                let Some(mut s) = old.filter(|s| {
                    s.room.owner == uid && matches!(s.state, State::Invited | State::Active)
                }) else {
                    return;
                };
                let n = s.native.as_mut().unwrap();
                if code == 3007 && !n.requested {
                    return;
                }
                n.synced = false;
                n.requested = false;
                s.state = if body == Body::Dismiss {
                    State::Closed
                } else {
                    State::Removed
                };
                s.room.members.clear();
                s
            }
            Body::Retrieve(target) => {
                if old
                    .as_ref()
                    .is_some_and(|s| current(s) && s.room.joined(uid) && uid != s.me)
                {
                    self.withdraw_classic(&id, uid, &target, false);
                    self.room_event(Update::Recall {
                        addr: peer.addr,
                        room: Some(id),
                        author: uid.into(),
                        target,
                        outgoing: false,
                    });
                }
                return;
            }
            Body::Message(packet, mid, parts) => {
                if let Some(s) = old.filter(|s| current(s) && s.room.joined(uid)) {
                    self.classic_message(s, peer, packet, mid, parts)
                }
                return;
            }
        };
        revise(&mut s);
        self.remember(s);
    }

    fn classic_message(
        &mut self,
        s: Seat,
        peer: Peer,
        packet: u64,
        mid: Option<String>,
        parts: Vec<Part>,
    ) {
        use md5::{Digest, Md5};
        let Some(uid) = peer.classic_group_uid().map(str::to_owned) else {
            return;
        };
        // classic_receive validated this peer for this document. Keep the
        // same ports throughout admission and registration, even if the
        // directory's TTL expires while processing a multipart message.
        let port = group_port(&peer, false);
        let folder_port = group_port(&peer, true);
        let share_port = |folder| if folder { folder_port } else { port };
        let mut author = s.room.member(&uid).unwrap().clone();
        author.nick = peer.nick;
        let addr = peer.addr;
        let count = parts.iter().filter(|p| !matches!(p, Part::Text(_))).count();
        let admit = self.pool.has_capacity(count)
            && parts.iter().all(|part| match part {
                Part::Text(_) => true,
                Part::Image(o) => port.is_some() && !self.active_native_id(addr, o),
                Part::Share(o) => share_port(o.folder).is_some() && self.can_receive_share(addr, o),
            });
        // Classic counters can restart. Use the document UUID if present,
        // otherwise distinguish documents by body. This is a storage key only.
        let sequence = if mid.is_some() { 0 } else { packet };
        let single = parts.len() == 1;
        let identity = mid.clone().unwrap_or_else(|| format!("{parts:?}"));
        let scope = format!("{}:{uid}", s.room.id);
        match self
            .native
            .as_mut()
            .unwrap()
            .recent
            .accept(&scope, sequence, &identity, admit)
        {
            Some(true) => (),
            Some(false) => {
                self.diagnostics.record(Signal::DuplicateMessage);
                return;
            }
            None => {
                self.diagnostics.record(Signal::MessageDeferred);
                return;
            }
        }
        for (index, part) in parts.into_iter().enumerate() {
            let id = mid.clone().filter(|_| single).unwrap_or_else(|| {
                hex::encode(Md5::digest(format!(
                    "{scope}:{sequence}:{index}:{identity}"
                )))
            });
            let (text, mut file) = match part {
                Part::Text(text) => (text, None),
                Part::Share(offer) => {
                    let share_port = share_port(offer.folder).expect("admitted share");
                    let item =
                        self.incoming_share(addr, uid.clone(), share_port, offer, &s.room.id, &id);
                    self.room_files
                        .insert(item.uid.clone(), (s.room.id.clone(), uid.clone()));
                    let kind = if item.folder { "文件夹" } else { "文件" };
                    (format!("[{kind}] {}", item.file.name), Some(Box::new(item)))
                }
                Part::Image(offer) => {
                    let item = self.native_item(addr, uid.clone(), port.unwrap(), offer);
                    self.room_files
                        .insert(item.uid.clone(), (s.room.id.clone(), uid.clone()));
                    (format!("[图片] {}", item.file.name), Some(Box::new(item)))
                }
            };
            if let (Some(doc), Some(t)) = (&mid, file.as_mut()) {
                self.bind_classic_document(t, doc);
            }
            let mentions = if file.is_none() {
                mentioned(&s.room, &text)
            } else {
                vec![]
            };
            self.room_event(Update::Message {
                seat: s.clone(),
                text,
                file,
                packet,
                details: Box::new(Details {
                    document: mid.clone().filter(|_| !single),
                    id,
                    author: author.clone(),
                    mentions,
                    reply: None,
                    deliveries: vec![],
                }),
            });
        }
    }
    async fn publish_classic(
        &mut self,
        post: Post,
        files: Vec<Attachment>,
        recipients: Option<&[String]>,
    ) -> Result<()> {
        let seat = self.classic_seat(&post.room)?;
        check(current(&seat))?;
        let mut author = seat.room.member(&seat.me).unwrap().clone();
        author.nick = self.cfg.nick.clone();
        let mut rows = Vec::new();
        let mut header = vec![];
        if !post.text.trim().is_empty() || files.is_empty() {
            check(post.valid(&seat.room))?;
            let text = if let Some(q) = &post.reply {
                format!("「{}：{}」\n{}", q.name, q.excerpt, post.text)
            } else {
                post.text.clone()
            };
            if !valid_text(&text) {
                return Err(Error::Room("原生群文字须为 1 至 4096 字，包含引用"));
            }
            header.push(serde_json::json!({"txt":{"t":"normal","v":text}}));
            rows.push((post.clone(), None, Vec::new()));
        }
        let offset = rows.len();
        for f in &files {
            let (kind, path) = match f {
                Attachment::File(path) => ("文件", path),
                Attachment::MemberFile(path) => ("逐人发送", path),
                Attachment::Image(path) => ("图片", path),
                Attachment::Folder(tree) => ("文件夹", &tree.root),
            };
            let mut p = post.clone();
            p.text = format!(
                "[{kind}] {}",
                path.file_name()
                    .and_then(|v| v.to_str())
                    .ok_or(Error::File)?
            );
            if !rows.is_empty() {
                p.id = new_id();
                p.mentions.clear();
                p.reply = None;
            }
            check(p.valid(&seat.room))?;
            rows.push((p, None, vec![]));
        }
        let packet = classic_packet();
        let mut sent = false;
        for m in seat.recipients(recipients)? {
            let mut d = Delivery {
                individual: matches!(files.as_slice(), [Attachment::MemberFile(_)]),
                summary: None,
                member: m.clone(),
                status: "offline".into(),
                uid: None,
                route: None,
            };
            if let Some(addr) = self.group_peer(&m.id).map(|p| p.addr) {
                d.status = "failed".into();
                let mut parts = header.clone();
                let mut items = vec![];
                // Resolve the entire document before handing anything to ENet.
                let send = async {
                    if !self.pool.has_capacity(files.len()) {
                        return Err(Error::Capacity);
                    }
                    // MemberFile is validated as a standalone post. A successful
                    // 1009 is already on the wire. Never also enqueue a 3011 or
                    // bind a recallable group document to a direct invitation.
                    if let [Attachment::MemberFile(path)] = files.as_slice() {
                        items.push(
                            self.member_file(addr, m.id.clone(), path.clone(), &post)
                                .await?,
                        );
                        return Ok(());
                    }
                    for (i, f) in files.iter().enumerate() {
                        let p = &rows[offset + i].0;
                        let mut t = match f {
                            Attachment::Image(path) => {
                                self.group_image(
                                    addr,
                                    m.id.clone(),
                                    path.clone(),
                                    &mut parts,
                                    recipients.is_some(),
                                )
                                .await?
                            }
                            Attachment::MemberFile(_) => return Err(Error::File),
                            Attachment::File(path) => {
                                self.group_share(
                                    addr,
                                    m.id.clone(),
                                    path.clone(),
                                    None,
                                    p,
                                    &mut parts,
                                )
                                .await?
                            }
                            Attachment::Folder(tree) => {
                                self.group_share(
                                    addr,
                                    m.id.clone(),
                                    tree.root.clone(),
                                    Some(tree),
                                    p,
                                    &mut parts,
                                )
                                .await?
                            }
                        };
                        self.bind_classic_document(&mut t, &p.id);
                        items.push(t);
                    }
                    // Windows shows only the file card when file2 shares a
                    // document with text/images. Queue distinct ordered 3011s.
                    let frames = parts
                        .into_iter()
                        .enumerate()
                        .map(|(i, part)| {
                            let task = i.checked_sub(offset).map(|idx| items[idx].packet);
                            (
                                task,
                                if let Some(task) = task {
                                    group::document(&post.room, task, part, &rows[i].0.id)
                                } else {
                                    group::document(&post.room, packet, part, &post.id)
                                },
                            )
                        })
                        .collect();
                    self.native
                        .as_ref()
                        .and_then(|n| n.service(*addr.ip(), &m.id))
                        .ok_or(Error::Offline)?
                        .group(*addr.ip(), &m.id, frames)
                }
                .await;
                if send.is_ok() {
                    sent = true;
                    if offset == 1 {
                        d.status = "sent".into();
                        rows[0].2.push(d.clone());
                    }
                    for (item, (_, first, deliveries)) in items.into_iter().zip(&mut rows[offset..])
                    {
                        self.room_files
                            .insert(item.uid.clone(), (post.room.clone(), m.id.clone()));
                        d.uid = Some(item.uid.clone());
                        d.status = "pending".into();
                        deliveries.push(d.clone());
                        first.get_or_insert_with(|| Box::new(item));
                    }
                    continue;
                }
                self.discard_unsent(items);
            }
            for (_, _, list) in &mut rows {
                list.push(d.clone());
            }
        }
        if !sent {
            return Err(Error::Room(
                "没有可接收整条消息的在线成员，请检查附件、端口和队列",
            ));
        }
        for (p, file, deliveries) in rows {
            self.room_event(Update::Message {
                seat: seat.clone(),
                packet,
                text: p.text,
                details: Box::new(Details {
                    document: None,
                    id: p.id,
                    author: author.clone(),
                    mentions: p.mentions,
                    reply: p.reply,
                    deliveries,
                }),
                file,
            });
        }
        Ok(())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn preflight_and_dispatch_reject_ambiguous_uids_across_protocols() {
        let mut first = Peer::nwt_device(Addr::new(Ipv4Addr::LOCALHOST, 4100));
        first.nwt_uid = Some("shared".into());
        first.node = first.nwt_uid.clone();
        let mut other = Peer::nwt_device(Addr::new(Ipv4Addr::LOCALHOST, 4101));
        other.node = Some("shared".into());
        other.nwt_uid = Some("other".into());
        other.changed = true;
        let preflight = index_claims([&first].into_iter());
        assert_eq!(preflight["shared"], Some(&first));
        // An additional claim after planning invalidates the selected
        // recipient even if that other device is not itself eligible.
        let peers = [&first, &other];
        assert!(unique_claim(peers.into_iter(), "shared").is_none());
        let next = index_claims(peers.into_iter());
        assert!(next["shared"].is_none());
        assert_eq!(next["other"], Some(&other));
        assert_eq!(unique_claim([&first].into_iter(), "shared"), Some(&first));
        assert!(unique_claim(peers.into_iter(), "missing").is_none());
    }

    #[test]
    fn dual_protocol_group_files_never_use_direct_ports() {
        let mut peer = Peer::nwt_device(Addr::new(Ipv4Addr::LOCALHOST, 4100));
        peer.native_file_port = Some(6001);
        peer.native_info.folder_port = Some(6002);
        assert_eq!(group_port(&peer, false), Some(6001));
        assert_eq!(group_port(&peer, true), Some(6002));
        peer.fingerprint = Some("key".into());
        assert_eq!(group_port(&peer, false), None);
        assert_eq!(group_port(&peer, true), None);
        peer.native_info.group_port = Some(7001);
        peer.native_info.group_folder_port = Some(7002);
        assert_eq!(group_port(&peer, false), Some(7001));
        assert_eq!(group_port(&peer, true), Some(7002));
    }

    #[test]
    fn announcement_and_members_advance_independently_without_reviving_stale_lists() {
        let me = "a".repeat(32);
        let owner = "b".repeat(32);
        let members = [&me, &owner].map(|id| Member {
            id: id.clone(),
            nick: id.clone(),
            joined: true,
        });
        let mut seat = Seat {
            me,
            state: State::Active,
            room: Room {
                id: format!("nwt:{}", new_id()),
                owner: owner.clone(),
                name: "协作".into(),
                announcement: "旧".into(),
                members: members.to_vec(),
                version: 10,
            },
            native: Some(Classic {
                info_version: 4,
                user_version: 7,
                confirmed: true,
                synced: true,
                ..Default::default()
            }),
        };
        let stale = Info {
            owner,
            name: "协作".into(),
            announcement: "新".into(),
            info_version: 5,
            user_version: 6,
            users: Some(vec![members[1].clone()]),
        };
        update_members(&mut seat, stale.clone(), 3003).unwrap();
        assert!(current(&seat));
        assert_eq!(seat.room.members, members);
        assert_eq!(seat.room.announcement, "新");
        // A higher advertised user revision revokes sending until a matching
        // roster arrives, even if a newer announcement arrives first.
        let changed = Info {
            users: None,
            user_version: 9,
            ..stale.clone()
        };
        update_members(&mut seat, changed, 3002).unwrap();
        assert!(!current(&seat));
        let old = Info {
            users: Some(members.to_vec()),
            user_version: 8,
            info_version: 6,
            announcement: "再次更新".into(),
            ..stale.clone()
        };
        update_members(&mut seat, old, 3007).unwrap();
        assert!(!current(&seat));
        let fresh = Info {
            users: Some(members.to_vec()),
            user_version: 9,
            ..stale
        };
        update_members(&mut seat, fresh, 3007).unwrap();
        assert!(current(&seat));
        assert_eq!(seat.room.announcement, "再次更新");
    }
    #[test]
    fn classic_mention_is_delimited_unique_and_unambiguous() {
        let member = |nick: &str, id: &str| Member {
            id: id.into(),
            nick: nick.into(),
            joined: true,
        };
        let mut room = Room {
            id: String::new(),
            version: 1,
            name: String::new(),
            owner: String::new(),
            announcement: String::new(),
            members: vec![member("李", "012345"), member("李川", "112346")],
        };
        assert_eq!(mentioned(&room, "@李川，收到 @李川"), ["112346"]);
        assert!(mentioned(&room, "example@李 @李川西").is_empty());
        assert!(mentioned(&room, "「同事：你好 @李川 」\r\n收到").is_empty());
        assert_eq!(mentioned(&room, "「同事：原话」\n@李川 收到"), ["112346"]);
        room.members.push(member("李川", "212347"));
        assert_eq!(mentioned(&room, "@李川 @李川·12347"), ["212347"]);
    }
}
