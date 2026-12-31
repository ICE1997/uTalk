use serde::Serialize;
use std::net::SocketAddrV4 as Addr;

#[derive(Debug, Clone, Copy, Serialize, serde::Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub enum Client {
    #[serde(rename = "IPMsg")]
    IpMsg,
    #[serde(rename = "内网通")]
    Nwt,
}

#[derive(Debug, Clone, Copy, Serialize, serde::Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub enum Charset {
    Gbk,
    Utf8,
}

/// Self-reported Classic metadata. It never grants online or sending capabilities.
#[derive(Clone, Debug, Default, Serialize, serde::Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(default)]
pub struct NativeInfo {
    pub signature: String,
    #[serde(skip_deserializing)]
    pub folder_port: Option<u16>,
    // A dual-stack peer keeps encrypted direct messaging. Its Classic
    // transfer endpoints are usable only within a validated group.
    #[serde(skip_deserializing, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts", ts(optional))]
    pub group_port: Option<u16>,
    #[serde(skip_deserializing, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts", ts(optional))]
    pub group_folder_port: Option<u16>,
    pub groups: bool,
    pub status: Option<NativeStatus>,
    pub custom_avatar: bool,
    /// `ACTIVE_SEND` from the live card: the peer takes pushed files
    /// (1010/1014 OP 2) without asking. Never restored from a cache.
    #[serde(skip_deserializing)]
    pub active_send: bool,
    /// `HIDE_RECORD` from the live card: the peer takes 密聊 messages.
    /// Never restored from a cache.
    #[serde(skip_deserializing)]
    pub hide_record: bool,
    #[serde(skip)]
    pub avatar: Option<(u64, [u8; 16])>,
    /// Where the peer accepts a stream it asked us to dial (X_REVERSE_FILE_REQ).
    #[serde(skip)]
    pub file_reverse_port: Option<u16>,
    /// Where the peer accepts a folder stream it asked us to dial
    /// (X_REVERSE_FOLDER_REQ).
    #[serde(skip)]
    pub folder_reverse_port: Option<u16>,
}

#[derive(Clone, Copy, Debug, Serialize, serde::Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub enum NativeStatus {
    Available,
    Busy,
    Meeting,
    Away,
}

#[derive(Clone, Debug, Serialize, serde::Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct Peer {
    #[serde(default)]
    pub discovery_only: bool,
    /// Unverified, for the local address book only. Never a trust or routing key.
    #[serde(default)]
    pub nwt_uid: Option<String>,
    #[serde(default)]
    pub native_profile: bool,
    #[serde(default)]
    pub native_info: NativeInfo,
    /// The live ENet session advertised direct text. Do not infer file support.
    #[serde(default)]
    pub native_chat: bool,
    /// Live Classic TCP capability. The engine always resolves this from its own session.
    #[serde(default)]
    pub native_file_port: Option<u16>,
    /// The journal selected the native thread key before IPMsg was available.
    #[serde(default)]
    pub nwt_thread: bool,
    pub addr: Addr,
    pub nick: String,
    pub host: String,
    pub user: String,
    pub group: String,
    pub client: Client,
    pub charset: Charset,
    #[serde(default)]
    pub clipboard: bool,
    #[serde(default)]
    pub replies: bool,
    #[serde(default)]
    pub folders: bool,
    #[serde(default)]
    pub resume: bool,
    /// Asks us to dial back when it cannot reach our port (uTalk only).
    #[serde(default)]
    pub reverse: bool,
    /// Takes folders in uTalk groups (uTalk only).
    #[serde(default)]
    pub room_folders: bool,
    #[serde(default)]
    pub node: Option<String>,
    #[serde(default)]
    pub fingerprint: Option<String>,
    #[serde(default)]
    pub changed: bool,
}

impl Peer {
    pub fn companion_id(&self) -> Option<&str> {
        if self.client != Client::IpMsg
            || self.fingerprint.is_none()
            || self.changed
            || self.discovery_only
            || self.native_chat
            || self.nwt_uid.is_some()
        {
            return None;
        }
        self.node.as_deref()
    }

    /// Installation identifier of a live Classic group endpoint. This does
    /// not grant direct messaging, file access, or permission to send.
    pub fn classic_group_uid(&self) -> Option<&str> {
        if self.changed || !self.native_info.groups {
            return None;
        }
        if self.client == Client::Nwt && self.native_chat && self.fingerprint.is_none() {
            return self.nwt_uid.as_deref();
        }
        self.companion_id()
    }

    pub fn nwt_device(addr: Addr) -> Self {
        Self {
            addr,
            nick: addr.ip().to_string(),
            user: String::new(),
            host: String::new(),
            group: String::new(),
            client: Client::Nwt,
            charset: Charset::Gbk,
            clipboard: false,
            replies: false,
            folders: false,
            resume: false,
            reverse: false,
            room_folders: false,
            node: None,
            fingerprint: None,
            changed: false,
            discovery_only: true,
            nwt_uid: None,
            native_profile: false,
            native_info: Default::default(),
            native_chat: false,
            native_file_port: None,
            nwt_thread: false,
        }
    }
}
