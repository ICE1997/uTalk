//! Stable protocol interfaces and independent wire adapters.
pub mod ipmsg;
pub mod nwt;
pub mod utalk;

pub use ipmsg::{IpMsg, encodable};
use thiserror::Error;
pub use utalk_domain::{Charset, Client, FileMeta, Quote, valid_id};

pub const MAX_PACKET: usize = 8192;
#[derive(Debug, Error, PartialEq)]
pub enum Error {
    #[error("无效的 IPMsg 报文")]
    Invalid,
    #[error("暂不支持该协议版本或消息类型")]
    Unsupported,
    #[error("字符编码错误，旧客户端仅支持 GBK")]
    Encoding,
    #[error("消息过长，报文最多 8192 字节")]
    TooLong,
    #[error("昵称须为 1 至 24 个可用 GBK 表示的字符，不能包含控制符")]
    Nickname,
    #[error("文件名不安全、过长或文件大小不受支持")]
    FileName,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Presence {
    Entry,
    Answer,
    Absence,
}

impl From<utalk_domain::InvalidFileName> for Error {
    fn from(_: utalk_domain::InvalidFileName) -> Self {
        Self::FileName
    }
}
#[derive(Debug, PartialEq)]
pub enum Body {
    Online {
        kind: Presence,
        nick: String,
        group: String,
    },
    Exit,
    Reply {
        content: String,
        quote: Quote,
        receipt: bool,
    },
    Text {
        content: String,
        receipt: bool,
    },
    Files {
        content: String,
        files: Vec<FileMeta>,
        receipt: bool,
    },
    Space {
        data: String,
        file: Option<FileMeta>,
    },
    GetFile {
        packet: u64,
        file: u32,
        offset: u64,
    },
    RejectFile {
        packet: u64,
        file: u32,
    },
    Release(u64),
    Ack(u64),
    /// uTalk only: the receiver of `packet`/`file` cannot reach the sender
    /// and asks it to dial back. The sender answers on a new secure
    /// connection whose first message repeats this body.
    Reverse {
        packet: u64,
        file: u32,
        ticket: u64,
    },
}

#[derive(Debug, PartialEq)]
pub struct Packet {
    pub nwt_uid: Option<String>,
    pub client: Client,
    pub id: u64,
    pub user: String,
    pub host: String,
    pub charset: Charset,
    pub body: Body,
    pub files: bool,
    pub clipboard: bool,
    pub replies: bool,
    pub folders: bool,
    pub resume: bool,
    /// Takes [`Body::Reverse`] for its downloads (uTalk `reverse/1`).
    pub reverse: bool,
    /// Takes folders in uTalk groups (`Wire::Folder`, uTalk `room-folder/1`).
    pub room_folders: bool,
    pub node: Option<String>,
    pub fingerprint: Option<String>,
}

/// New dialects can map their frames to the same domain events.
pub trait Codec: Send + Sync {
    fn decode(&self, bytes: &[u8]) -> Result<Packet, Error>;
    fn encode(&self, id: u64, body: &Body, charset: Charset) -> Result<Vec<u8>, Error>;
}
