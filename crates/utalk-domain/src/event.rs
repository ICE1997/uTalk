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
    Transfer {
        item: Transfer,
    },
    Warning {
        detail: String,
    },
}
