//! Validate the live sender and group scope before applying a frame.
use super::{
    current,
    roster::{add_invitees, change_members, revise, update_members},
    session::group_port,
};
use crate::nwt_codec::{
    Part,
    group::{self, Body, Frame, Info},
};
use crate::rooms::{Classic, Details, Member, Room, Seat, State, Update};
use crate::{Engine, Peer, Signal};
use utalk_protocol::valid_id;

impl Engine {
    pub(crate) fn classic_receive(&mut self, uid: &str, frame: Frame) {
        let Some(peer) = self.group_peer(uid).cloned() else {
            return;
        };
        let Frame { id, code, body } = frame;
        let old = self.classic_seat(&id).ok();
        let me = self.groups.book.me.clone();
        if !valid_id(&me) {
            return;
        }
        let mut s = match body {
            Body::Update(info) => {
                let Some(seat) = self.owner_update(uid, id, code, info, old, &peer.nick) else {
                    return;
                };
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
            Body::Invite(users) => {
                let Some(mut s) = old.filter(|s| s.room.owner == me) else {
                    return;
                };
                let online = |id: &str| self.group_peer(id).map(|p| p.nick.clone());
                if !add_invitees(&mut s, uid, users, online) {
                    return;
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

    fn owner_update(
        &mut self,
        uid: &str,
        id: String,
        code: u32,
        info: Info,
        old: Option<Seat>,
        nick: &str,
    ) -> Option<Seat> {
        if info.owner != uid {
            return None;
        }
        let mut seat = if let Some(s) = old
            .as_ref()
            .filter(|s| matches!(s.state, State::Invited | State::Active))
        {
            if s.room.owner != uid || (code == 3007 && !s.native.as_ref().unwrap().requested) {
                return None;
            }
            s.clone()
        } else {
            if !matches!(code, 3000 | 3003)
                || !self.groups.book.has_space()
                || old.as_ref().is_some_and(|s| {
                    s.room.owner != uid
                        || s.state == State::Closed
                        || code == 3003
                            && info.user_version <= s.native.as_ref().unwrap().user_version
                })
            {
                return None;
            }
            Seat {
                me: self.groups.book.me.clone(),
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
                        nick: nick.to_owned(),
                        joined: true,
                    }],
                },
            }
        };
        if code == 3000 && seat.state == State::Active && current(&seat) {
            if seat.native.as_ref().unwrap().explicit {
                let _ = self.group_send(uid, group::response(&id, &self.cfg.nick, true));
            }
            return None;
        }
        update_members(&mut seat, info, code)?;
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
            if seat.room == prev.room && seat.state == prev.state && seat.native == prev.native {
                self.groups.book.seats.insert(id, seat);
                return None;
            }
            seat.room.version = prev.room.version;
        }
        Some(seat)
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
            .discovery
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
                    self.groups
                        .files
                        .insert(item.uid.clone(), (s.room.id.clone(), uid.clone()));
                    let kind = if item.folder { "文件夹" } else { "文件" };
                    (format!("[{kind}] {}", item.file.name), Some(Box::new(item)))
                }
                Part::Image(offer) => {
                    let item = self.native_item(addr, uid.clone(), port.unwrap(), offer);
                    self.groups
                        .files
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

#[cfg(test)]
mod tests {
    use super::{Member, Room, mentioned};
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
