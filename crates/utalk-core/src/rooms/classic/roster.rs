//! Reconcile independent owner and member versions, and retry missing lists.
use super::current;
use crate::nwt_codec::group::{self, Info};
use crate::rooms::{Member, Seat, State};
use crate::{Addr, Engine, Signal};
use std::time::Duration;
use tokio::time::Instant;

fn follows_owner(s: &Seat) -> bool {
    s.state == State::Active && s.room.owner != s.me && s.native.is_some()
}
const RECHECK: Duration = Duration::from_secs(180);
fn roster_delay(attempt: u8) -> Duration {
    Duration::from_secs((5u64 << attempt.min(4)).min(60))
}

pub(super) fn revise(s: &mut Seat) {
    s.room.version = s.room.version.saturating_add(1);
}
pub(super) fn change_members(s: &mut Seat) {
    let versions = s.native.as_mut().unwrap();
    versions.info_version = versions.info_version.saturating_add(1);
    versions.user_version = versions.user_version.saturating_add(1);
}
pub(super) fn update_members(seat: &mut Seat, info: Info, code: u32) -> Option<()> {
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

/// Owner side of a member's 3012 request. Classic 3.4 adds the users without
/// asking its owner when the sender is a member, skipping current members and
/// offline users. Invitees still accept with 3001, as for the owner's invite.
/// `online` returns the nick of a live Classic group peer.
pub(super) fn add_invitees(
    s: &mut Seat,
    sender: &str,
    users: Vec<Member>,
    online: impl Fn(&str) -> Option<String>,
) -> bool {
    if s.room.owner != s.me || !current(s) || sender == s.me || !s.room.joined(sender) {
        return false;
    }
    let before = s.room.members.len();
    for user in users {
        if s.room.members.len() >= 32 {
            break;
        }
        if user.id == s.me || s.room.member(&user.id).is_some() {
            continue;
        }
        if let Some(nick) = online(&user.id) {
            s.room.members.push(Member {
                id: user.id,
                nick,
                joined: false,
            });
        }
    }
    s.room.members.len() > before
}

impl Engine {
    pub(super) fn push_group(&self, seat: &Seat, members_changed: bool) {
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
        for s in self.groups.book.seats.values().filter(|s| follows_owner(s)) {
            self.groups.retries.insert(s.room.id.clone(), (now, 0));
        }
    }
    // Attempt 0 is a regular recheck. Nonzero attempts are missing-list
    // retries and resume the longer interval once a full list arrives.
    pub(crate) fn retry_rosters(&mut self, now: Instant) {
        self.groups
            .retries
            .retain(|id, _| self.groups.book.seats.get(id).is_some_and(follows_owner));
        for s in self
            .groups
            .book
            .seats
            .values()
            .filter(|s| follows_owner(s) && current(s))
        {
            if self
                .groups
                .retries
                .get(&s.room.id)
                .is_none_or(|(_, n)| *n > 0)
            {
                self.groups
                    .retries
                    .insert(s.room.id.clone(), (now + RECHECK, 0));
            }
        }
        let due: Vec<_> = self
            .groups
            .book
            .seats
            .values()
            .filter(|s| {
                follows_owner(s)
                    && self
                        .groups
                        .retries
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
            if let Some(stored) = self.groups.book.seats.get_mut(&s.room.id) {
                // Preserve a previously issued request even if the send queue
                // is temporarily full and the earlier reply is still in flight.
                stored.native.as_mut().unwrap().requested |= s.native.unwrap().requested;
            }
        }
    }
    pub(super) fn query_group(&mut self, s: &mut Seat) {
        let id = &s.room.id;
        let tries = self.groups.retries.get(id).map_or(0, |(_, n)| *n);
        let sent = self
            .group_send(&s.room.owner, group::signal(3006, &s.room.id))
            .is_ok();
        let (delay, next) = if current(s) {
            (if sent { RECHECK } else { roster_delay(0) }, 0)
        } else {
            (roster_delay(tries), tries.saturating_add(1))
        };
        self.groups
            .retries
            .insert(id.clone(), (Instant::now() + delay, next));
        s.native.as_mut().unwrap().requested = sent;
    }
    pub(crate) fn classic_connected(&mut self, uid: &str) {
        let seats: Vec<_> = self
            .groups
            .book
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
        for s in self.groups.book.seats.values_mut() {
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
}

#[cfg(test)]
mod tests {
    use super::{Info, add_invitees, current, roster_delay, update_members};
    use crate::rooms::{Classic, Member, Room, Seat, State, new_id};

    #[test]
    fn member_invites_add_live_newcomers_only() {
        let id = |c: char| c.to_string().repeat(32);
        let member = |c: char, joined: bool| Member {
            id: id(c),
            nick: format!("用户{c}"),
            joined,
        };
        let owned = |me: char| Seat {
            me: id(me),
            state: State::Active,
            room: Room {
                id: format!("nwt:{}", new_id()),
                owner: id('a'),
                name: "协作".into(),
                announcement: String::new(),
                members: vec![member('a', true), member('b', true), member('c', false)],
                version: 3,
            },
            native: Some(Classic {
                confirmed: true,
                synced: true,
                ..Default::default()
            }),
        };
        let online = |uid: &str| (uid != id('e')).then(|| format!("在线{}", &uid[..1]));
        let asked = ['a', 'b', 'c', 'd', 'e', 'd']
            .map(|c| member(c, true))
            .to_vec();
        let mut s = owned('a');
        assert!(add_invitees(&mut s, &id('b'), asked.clone(), online));
        // The owner, members, pending invitees and offline users are skipped.
        // The nick comes from our directory, not the request.
        assert_eq!(s.room.members.len(), 4);
        assert_eq!(
            s.room.members[3],
            Member {
                id: id('d'),
                nick: "在线d".into(),
                joined: false
            }
        );
        // Only a joined member of a group we own and have in sync may ask.
        for (sender, mut seat) in [
            ('c', owned('a')),
            ('z', owned('a')),
            ('a', owned('a')),
            ('b', owned('b')),
        ] {
            assert!(!add_invitees(&mut seat, &id(sender), asked.clone(), online));
            assert_eq!(seat.room.members.len(), 3);
        }
        let mut closed = owned('a');
        closed.state = State::Closed;
        assert!(!add_invitees(&mut closed, &id('b'), asked.clone(), online));
        // A group is capped at 32 including the owner.
        let mut full = owned('a');
        let extra: Vec<_> = (0..40u8)
            .map(|n| Member {
                id: format!("{n:032x}"),
                nick: String::new(),
                joined: true,
            })
            .collect();
        assert!(add_invitees(&mut full, &id('b'), extra, |_| Some(
            "x".into()
        )));
        assert_eq!(full.room.members.len(), 32);
    }
    #[test]
    fn retry_delay_is_bounded() {
        assert_eq!(
            [0, 1, 2, 3, 4, 255].map(|n| roster_delay(n).as_secs()),
            [5, 10, 20, 40, 60, 60]
        );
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
}
