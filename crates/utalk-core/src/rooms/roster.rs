//! 群成员表生效、分发与重连同步。只有群主能推进 uTalk 成员表版本。
use super::{Member, Room, Seat, State, Update, Wire, check};
use crate::{Addr, Engine, Error, Result, Stage};
use std::collections::HashSet;

pub(super) enum MembershipChange {
    Join,
    Leave,
}

fn sync_request(seat: &Seat, peer: &str) -> Option<Wire> {
    if seat.native.is_some() {
        return None;
    }
    if seat.me == seat.room.owner && seat.state == State::Active && seat.room.member(peer).is_some()
    {
        return Some(Wire::Roster(seat.room.clone()));
    }
    if seat.room.owner != peer {
        return None;
    }
    match seat.state {
        State::Left => Some(Wire::Leave(seat.room.id.clone())),
        State::Invited | State::Active => Some(Wire::Sync(seat.room.id.clone())),
        State::Removed | State::Closed => None,
    }
}

impl Engine {
    pub(super) fn remember(&mut self, seat: Seat) {
        // 同一台设备可能参加多个群。撤销附件和待确认的文字时必须同时匹配群和成员。
        let awaiting_sync = seat.native.as_ref().is_some_and(|native| !native.synced);
        let revoked = |room: &str, node: &str| {
            room == seat.room.id
                && (seat.state != State::Active || awaiting_sync || !seat.room.joined(node))
        };
        self.pool
            .invalidate_shares(|link| revoked(&link.room, &link.member));
        let cancelled: HashSet<_> = self
            .groups
            .files
            .iter()
            .filter(|(_, (room, node))| revoked(room, node))
            .map(|(id, _)| id.clone())
            .collect();
        if seat.state == State::Active && awaiting_sync {
            self.mark_group_interrupted(&cancelled);
        }
        self.terminate(
            |transfer| cancelled.contains(&transfer.uid),
            Stage::Cancelled,
        );
        self.messaging
            .receipts
            .revoke_rooms(|(room, node)| revoked(room, node), &self.emit);
        self.groups
            .book
            .seats
            .insert(seat.room.id.clone(), seat.clone());
        self.room_event(Update::Roster(seat))
    }

    pub(super) async fn share_roster(&mut self, seat: Seat, previous: Vec<Member>) -> Result<()> {
        let room = &seat.room;
        check(room.valid())?;
        self.payload(&self.groups.book.me, Wire::Roster(room.clone()))?;
        self.remember(seat.clone());
        for member in previous.iter().filter(|member| member.id != seat.me) {
            if seat.state == State::Closed || room.member(&member.id).is_none() {
                let _ = self
                    .control(
                        &member.id,
                        Wire::Removed {
                            id: room.id.clone(),
                            version: room.version,
                        },
                    )
                    .await;
            }
        }
        if seat.state == State::Active {
            for member in room.members.iter().filter(|member| member.id != seat.me) {
                let _ = self.control(&member.id, Wire::Roster(room.clone())).await;
            }
        }
        Ok(())
    }

    pub(crate) async fn sync_rooms(&mut self, addr: Addr) {
        let Some(node) = self
            .peers
            .get(&addr)
            .and_then(|(peer, _)| peer.node.clone())
        else {
            return;
        };
        let requests: Vec<_> = self
            .groups
            .book
            .seats
            .values()
            .filter_map(|seat| sync_request(seat, &node))
            .collect();
        for request in requests {
            let _ = self.control(&node, request).await;
        }
    }

    pub(super) async fn reply_to_sync(&mut self, from: &str, id: String) -> Result<()> {
        let seat = self.seat(&id)?;
        check(seat.room.owner == seat.me)?;
        let response = if seat.room.member(from).is_some() && seat.state == State::Active {
            Wire::Roster(seat.room)
        } else {
            Wire::Removed {
                id,
                version: seat.room.version,
            }
        };
        self.control(from, response).await.map(|_| ())
    }

    pub(super) fn remove_membership(&mut self, from: &str, id: &str, version: u32) -> Result<()> {
        let mut seat = self.seat(id)?;
        check(seat.room.owner == from)?;
        if version > seat.room.version {
            seat.room.version = version;
            seat.state = State::Removed;
            self.remember(seat);
        }
        Ok(())
    }

    pub(super) async fn on_roster(&mut self, from: &str, room: Room) -> Result<()> {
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

    pub(super) async fn update_membership(
        &mut self,
        from: &str,
        id: &str,
        change: MembershipChange,
    ) -> Result<()> {
        let mut seat = self.seat(id)?;
        check(seat.me == seat.room.owner && seat.state == State::Active)?;
        let Some(index) = seat
            .room
            .members
            .iter()
            .position(|member| member.id == from)
        else {
            // 重复退出无需再次推进版本，未受邀的加入请求必须拒绝。
            return check(matches!(change, MembershipChange::Leave));
        };
        let previous = seat.room.members.clone();
        match change {
            MembershipChange::Join if seat.room.members[index].joined => {
                self.control(from, Wire::Roster(seat.room)).await?;
                return Ok(());
            }
            MembershipChange::Join => seat.room.members[index].joined = true,
            MembershipChange::Leave => seat.room.members.retain(|member| member.id != from),
        }
        seat.room.version = seat.room.version.checked_add(1).ok_or(Error::Address)?;
        self.share_roster(seat, previous).await
    }
}

#[cfg(test)]
mod tests {
    use super::{Member, Room, Seat, State, Wire, sync_request};

    #[test]
    fn reconnect_only_syncs_utalk_members_with_the_owner() {
        let room = Room {
            id: "room".into(),
            name: "测试群".into(),
            owner: "owner".into(),
            members: ["owner", "member"]
                .map(|id| Member {
                    id: id.into(),
                    nick: id.into(),
                    joined: true,
                })
                .into(),
            version: 1,
            announcement: String::new(),
        };
        let mut seat = Seat {
            room,
            me: "member".into(),
            native: None,
            state: State::Active,
        };
        assert!(sync_request(&seat, "other").is_none());
        assert!(matches!(sync_request(&seat, "owner"), Some(Wire::Sync(id)) if id == "room"));
        seat.state = State::Left;
        assert!(matches!(sync_request(&seat, "owner"), Some(Wire::Leave(id)) if id == "room"));
        seat.state = State::Removed;
        assert!(sync_request(&seat, "owner").is_none());

        seat.me = "owner".into();
        seat.state = State::Active;
        assert!(matches!(
            sync_request(&seat, "member"),
            Some(Wire::Roster(_))
        ));
        assert!(sync_request(&seat, "other").is_none());
        seat.native = Some(Default::default());
        assert!(sync_request(&seat, "member").is_none());
    }
}
