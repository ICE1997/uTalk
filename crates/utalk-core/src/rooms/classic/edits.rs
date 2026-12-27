//! Local owner edits and explicit invitation decisions.
use super::{
    current,
    roster::{change_members, revise},
};
use crate::nwt_codec::group;
use crate::rooms::label;
use crate::rooms::{Classic, Edit, Member, Room, Seat, State, check};
use crate::{Engine, Error, Result};
use utalk_protocol::valid_id;

impl Engine {
    pub(super) fn edit_classic(&mut self, edit: Edit) -> Result<()> {
        match edit {
            Edit::Save {
                id,
                version,
                name,
                members,
                announcement,
            } => self.save_classic(id, version, name, members, announcement),
            Edit::Join { id } => self.join_classic(&id),
            Edit::Leave { id } => self.leave_classic(&id),
        }
    }

    fn save_classic(
        &mut self,
        id: String,
        version: u32,
        name: String,
        members: Vec<String>,
        announcement: String,
    ) -> Result<()> {
        let me = self.groups.book.me.clone();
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
                    && !self.groups.book.seats.contains_key(&id)
                    && self.groups.book.has_space(),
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
        Ok(())
    }

    fn join_classic(&mut self, id: &str) -> Result<()> {
        let mut s = self.classic_seat(id)?;
        check(
            s.state == State::Invited
                || s.state == State::Active && !current(&s) && s.room.owner != s.me,
        )?;
        let n = s.native.as_ref().unwrap();
        if n.explicit && (!n.confirmed || s.state == State::Invited) {
            self.group_send(&s.room.owner, group::response(id, &self.cfg.nick, true))?;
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
        Ok(())
    }

    fn leave_classic(&mut self, id: &str) -> Result<()> {
        let mut s = self.classic_seat(id)?;
        check(matches!(s.state, State::Invited | State::Active))?;
        if s.room.owner == self.groups.book.me {
            for m in &s.room.members {
                let _ = self.group_send(&m.id, group::signal(3008, id));
            }
            s.state = State::Closed;
        } else {
            let n = s.native.as_ref().unwrap();
            let data = if s.state == State::Invited && n.explicit {
                group::response(id, &self.cfg.nick, false)
            } else {
                group::signal(3009, id)
            };
            let _ = self.group_send(&s.room.owner, data);
            s.state = State::Left;
            s.room.members.clear();
        }
        s.native.as_mut().unwrap().synced = false;
        revise(&mut s);
        self.remember(s);
        Ok(())
    }
}
