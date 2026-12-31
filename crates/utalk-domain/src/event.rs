//! Ordered changes emitted by the communication engine for consumers such as the journal.
use crate::{Peer, Quote, Transfer, rooms};
use serde::Serialize;
use std::net::SocketAddrV4 as Addr;

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum Event {
    Space(Box<rooms::Update>),
    Online {
        peer: Peer,
    },
    Offline {
        addr: Addr,
        /// Last observation (Unix milliseconds), excluding the expiry grace period.
        last_seen: i64,
    },
    Incoming {
        /// Position in the source document, including image slots.
        #[serde(skip)]
        segment: u16,
        /// Classic direct document UUID, independent of the receipt counter.
        document: Option<String>,
        addr: Addr,
        id: u64,
        text: String,
    },
    /// A 内网通 offline message, kept at its original time (Unix ms).
    Replayed {
        #[serde(skip)]
        segment: u16,
        document: Option<String>,
        addr: Addr,
        id: u64,
        text: String,
        at: i64,
    },
    /// A 内网通 密聊 message: shown once, never stored.
    Secret {
        addr: Addr,
        text: String,
    },
    Reply {
        /// Classic direct document UUID, independent of the receipt counter.
        document: Option<String>,
        addr: Addr,
        id: u64,
        text: String,
        quote: Quote,
        outgoing: bool,
    },
    Outgoing {
        /// Local correlation only. Neither packet numbers nor text identify a batch item.
        #[serde(skip)]
        batch_item: Option<String>,
        /// Classic direct document UUID, independent of the receipt counter.
        document: Option<String>,
        addr: Addr,
        id: u64,
        text: String,
    },
    Delivered {
        addr: Addr,
        id: u64,
    },
    Timeout {
        addr: Addr,
        id: u64,
    },
    /// A direct Classic peer is typing (1008 X_SEND_WRITTING).
    Typing {
        addr: Addr,
    },
    Transfer {
        item: Transfer,
    },
    Warning {
        detail: String,
    },
    /// A warning that no longer holds, with its exact text.
    Resolved {
        detail: String,
    },
    /// A 内网通 peer shook our window (振屏). Nothing is recorded.
    Shake {
        addr: Addr,
    },
}
