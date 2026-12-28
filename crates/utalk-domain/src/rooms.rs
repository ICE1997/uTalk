//! Roster and post invariants shared by both group transports.
pub use crate::group::{Book, TextIdentity, TextPlan, TextResult, TextRetry, Update};
use crate::valid_id;
use serde::{Deserialize, Serialize};
use std::{collections::HashSet, net::SocketAddrV4 as Addr};
pub fn label(s: &str, max: usize) -> bool {
    !s.trim().is_empty() && s.chars().count() <= max && !s.chars().any(char::is_control)
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct Member {
    pub id: String,
    pub nick: String,
    pub joined: bool,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct Room {
    pub id: String,
    pub owner: String,
    pub version: u32,
    pub name: String,
    pub members: Vec<Member>,
    pub announcement: String,
}
impl Room {
    pub fn member(&self, id: &str) -> Option<&Member> {
        self.members.iter().find(|m| m.id == id)
    }
    pub fn joined(&self, id: &str) -> bool {
        self.member(id).is_some_and(|m| m.joined)
    }
    pub fn valid(&self) -> bool {
        let mut seen = HashSet::new();
        valid_id(&self.id)
            && self.version > 0
            && label(&self.name, 32)
            && self.announcement.chars().count() <= 240
            && !self.announcement.contains('\0')
            && self.members.len() <= 32
            && self.joined(&self.owner)
            && self
                .members
                .iter()
                .all(|m| valid_id(&m.id) && label(&m.nick, 24) && seen.insert(&m.id))
    }
}
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(rename = "SeatState"))]
#[serde(rename_all = "camelCase")]
pub enum State {
    Active,
    Invited,
    Left,
    Removed,
    Closed,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(rename = "ReplySnippet"))]
pub struct Snippet {
    pub id: String,
    pub author: String,
    pub name: String,
    pub excerpt: String,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Post {
    pub room: String,
    pub version: u32,
    pub id: String,
    pub text: String,
    pub reply: Option<Snippet>,
    pub mentions: Vec<String>,
}
impl Post {
    pub fn valid(&self, room: &Room) -> bool {
        valid_id(&self.id)
            && self.version == room.version
            && self.room == room.id
            && !self.text.trim().is_empty()
            && !self.text.contains('\0')
            && self.mentions.len() <= 32
            && self.mentions.iter().all(|id| room.joined(id))
            && self.reply.as_ref().is_none_or(|q| {
                valid_id(&q.id)
                    && valid_id(&q.author)
                    && label(&q.name, 24)
                    && q.excerpt.chars().count() <= 120
            })
    }
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct TransferSummary {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    pub done: u64,
    pub resumed: u64,
    pub elapsed_ms: u64,
    pub repeated: bool,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct Delivery {
    /// This recipient gets an individual invitation, not a downloadable card.
    #[serde(default)]
    pub individual: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<TransferSummary>,
    pub member: Member,
    pub status: String,
    pub uid: Option<String>,
    #[serde(skip)]
    pub route: Option<(Addr, u64)>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(rename = "PostDetails"))]
pub struct Details {
    /// One Classic document can render as several local rows.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub document: Option<String>,
    pub id: String,
    pub author: Member,
    pub mentions: Vec<String>,
    pub reply: Option<Snippet>,
    pub deliveries: Vec<Delivery>,
}
