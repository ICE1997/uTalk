//! Session membership shared by the uTalk and Classic group adapters.
use crate::rooms::{Member, Room, State};
use crate::{Charset, Client, Peer};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::net::Ipv4Addr;
use std::net::SocketAddrV4 as Addr;
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(rename = "ClassicSeat"))]
pub struct Classic {
    pub info_version: u32,
    pub user_version: u32,
    pub explicit: bool,
    pub synced: bool,
    #[serde(default)]
    pub confirmed: bool,
    #[serde(default)]
    pub min_user_version: u32,
    #[serde(skip)]
    pub requested: bool,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct Seat {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub native: Option<Classic>,
    pub room: Room,
    pub me: String,
    pub state: State,
}
#[derive(Debug, Clone, Copy)]
pub struct InvalidRecipients;

impl Seat {
    /// Validate all requested IDs before returning any recipients. An empty or
    /// stale selection must never turn into a message to the entire group.
    pub fn recipients(
        &self,
        selected: Option<&[String]>,
    ) -> Result<Vec<&Member>, InvalidRecipients> {
        let mut members: Vec<_> = self
            .room
            .members
            .iter()
            .filter(|m| m.joined && m.id != self.me)
            .collect();
        if let Some(ids) = selected {
            if ids.is_empty() || ids.len() > members.len() {
                return Err(InvalidRecipients);
            }
            let mut pending: HashSet<_> = ids.iter().collect();
            if pending.len() != ids.len() {
                return Err(InvalidRecipients);
            }
            members.retain(|m| pending.remove(&m.id));
            if !pending.is_empty() {
                return Err(InvalidRecipients);
            }
        }
        Ok(members)
    }

    pub fn key(&self) -> String {
        format!("room:{}", self.room.id)
    }
    pub fn peer(&self) -> Peer {
        Peer {
            addr: Addr::new(Ipv4Addr::UNSPECIFIED, 0),
            user: self.room.id.clone(),
            host: "room".into(),
            nick: self.room.name.clone(),
            group: String::new(),
            client: Client::IpMsg,
            charset: Charset::Utf8,
            clipboard: true,
            replies: true,
            folders: false,
            resume: false,
            reverse: false,
            room_folders: false,
            node: None,
            fingerprint: None,
            changed: false,
            discovery_only: false,
            nwt_uid: None,
            native_profile: false,
            native_info: Default::default(),
            native_chat: false,
            native_file_port: None,
            nwt_thread: false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn explicit_selection_is_all_or_nothing_and_keeps_roster_order() {
        let seat = Seat {
            me: "me".into(),
            state: State::Active,
            native: None,
            room: Room {
                id: "r".into(),
                version: 1,
                owner: "me".into(),
                name: "test".into(),
                announcement: String::new(),
                members: ["me", "a", "b", "invited"]
                    .map(|id| Member {
                        id: id.into(),
                        nick: id.into(),
                        joined: id != "invited",
                    })
                    .into(),
            },
        };
        for ids in [
            vec![],
            vec!["me"],
            vec!["invited"],
            vec!["a", "missing"],
            vec!["a", "a"],
        ] {
            let ids: Vec<String> = ids.into_iter().map(String::from).collect();
            assert!(seat.recipients(Some(&ids)).is_err());
        }
        let both = seat.recipients(Some(&["b".into(), "a".into()])).unwrap();
        assert_eq!(both, seat.recipients(None).unwrap());
        assert_eq!(both[0].id, "a");
        assert_eq!(both[1].id, "b");
    }
}
