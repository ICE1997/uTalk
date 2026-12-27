//! uTalk 群的本地编辑和邀请决定。加入请求要等群主返回新版成员表才生效。
use super::{Edit, Member, Room, Seat, State, Wire, check};
use crate::{Engine, Error, Result};

impl Engine {
    pub(super) async fn edit_utalk_room(&mut self, edit: Edit) -> Result<()> {
        match edit {
            Edit::Save {
                id,
                version,
                name,
                members,
                announcement,
            } => {
                self.save_utalk_room(id, version, name, members, announcement)
                    .await
            }
            Edit::Join { id } => {
                let seat = self.seat(&id)?;
                check(seat.state == State::Invited)?;
                self.control(&seat.room.owner, Wire::Join(id)).await?;
                Ok(())
            }
            Edit::Leave { id } => self.leave_utalk_room(id).await,
        }
    }

    async fn save_utalk_room(
        &mut self,
        id: String,
        version: u32,
        name: String,
        members: Vec<String>,
        announcement: String,
    ) -> Result<()> {
        let owner = self.groups.book.me.clone();
        let previous = if version == 0 {
            check(!self.groups.book.seats.contains_key(&id) && !members.is_empty())?;
            vec![]
        } else {
            let seat = self.seat(&id)?;
            check(
                seat.room.owner == owner
                    && seat.room.version == version
                    && seat.state == State::Active,
            )?;
            seat.room.members
        };
        if members.len() > 31 {
            return Err(Error::Room("每群最多 32 人，包含群主"));
        }
        let mut roster = vec![Member {
            id: owner.clone(),
            nick: self.cfg.nick.clone(),
            joined: true,
        }];
        for member_id in members {
            // 老成员即使离线也要保留加入状态。新成员必须先解析到当前在线设备。
            let member = match previous.iter().find(|member| member.id == member_id) {
                Some(existing) => existing.clone(),
                None => Member {
                    nick: self.endpoint(&member_id)?.nick,
                    id: member_id,
                    joined: false,
                },
            };
            roster.push(member);
        }
        let room = Room {
            id,
            owner: owner.clone(),
            name: name.trim().into(),
            members: roster,
            announcement,
            version: version.checked_add(1).ok_or(Error::Address)?,
        };
        self.share_roster(
            Seat {
                native: None,
                room,
                me: owner,
                state: State::Active,
            },
            previous,
        )
        .await
    }

    async fn leave_utalk_room(&mut self, id: String) -> Result<()> {
        let mut seat = self.seat(&id)?;
        check(matches!(seat.state, State::Active | State::Invited))?;
        if seat.room.owner == self.groups.book.me {
            seat.state = State::Closed;
            seat.room.version = seat.room.version.saturating_add(1);
            let previous = seat.room.members.clone();
            return self.share_roster(seat, previous).await;
        }
        // 群主暂时离线时，本地先标记退出，重连后补发 Leave。
        seat.state = State::Left;
        let _ = self.control(&seat.room.owner, Wire::Leave(id)).await;
        self.remember(seat);
        Ok(())
    }
}
