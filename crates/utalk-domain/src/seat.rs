//! Session membership shared by the uTalk and Classic group adapters.
use crate::rooms::{Room, State};
use crate::{Charset, Client, Peer};
use serde::{Deserialize, Serialize};
use std::net::Ipv4Addr;
use std::net::SocketAddrV4 as Addr;
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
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
pub struct Seat {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub native: Option<Classic>,
    pub room: Room,
    pub me: String,
    pub state: State,
}
impl Seat {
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
