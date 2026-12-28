//! Local read models. Runtime transfer plans are omitted on serialization.
use crate::{DocumentId, Peer, Transfer, rooms};
use serde::Serialize;
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct ReplyRef {
    pub target: Option<i64>,
    pub mine: bool,
    pub excerpt: String,
}

#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct Message {
    pub device: Option<String>,
    /// Classic direct text segments and inline images share this identity.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts", ts(optional))]
    pub document_id: Option<DocumentId>,
    pub details: Option<Box<rooms::Details>>,
    pub recalled: bool,
    pub id: i64,
    pub packet: String,
    pub text: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts", ts(optional))]
    pub original_text: Option<String>,
    pub starred: bool,
    pub quote: Option<ReplyRef>,
    pub at: i64,
    pub status: Option<String>,
    pub transfer: Option<Box<Transfer>>,
}

#[derive(Debug, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct TransferRecord {
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts", ts(optional))]
    pub details: Option<rooms::Details>,
    pub id: i64,
    pub key: String,
    pub at: i64,
    pub item: Transfer,
}

#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct Thread {
    pub key: String,
    pub peer: Peer,
    pub last: Message,
    pub unread: i64,
    pub first_unread: Option<i64>,
    pub mentioned: bool,
    pub hidden: bool,
}

#[derive(Debug, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct Page {
    pub messages: Vec<Message>,
    pub more: bool,
}
