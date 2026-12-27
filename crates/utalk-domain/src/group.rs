//! Group state snapshots and text delivery records shared with history.
use crate::rooms::{Details, State};
use crate::{Seat, Transfer};
use serde::{Deserialize, Serialize};
use std::{collections::HashMap, net::SocketAddrV4 as Addr};

#[derive(Default)]
pub struct Book {
    pub me: String,
    pub seats: HashMap<String, Seat>,
}

#[derive(Debug, Clone, Serialize)]
pub enum Update {
    Roster(Seat),
    Text(Box<TextPlan>),
    TextResult(TextResult),
    Message {
        seat: Seat,
        packet: u64,
        text: String,
        details: Box<Details>,
        file: Option<Box<Transfer>>,
    },
    Recall {
        addr: Addr,
        room: Option<String>,
        author: String,
        target: String,
        outgoing: bool,
    },
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct TextIdentity {
    pub addr: Addr,
    pub fingerprint: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
pub struct TextPlan {
    pub seat: Seat,
    pub packet: u64,
    pub text: String,
    pub details: Box<Details>,
    pub automatic: bool,
    pub identities: HashMap<String, TextIdentity>,
}

#[derive(Debug)]
pub struct TextRetry {
    pub claim: String,
    pub member: String,
    pub author: String,
    pub owner: String,
    pub identity: Option<TextIdentity>,
    pub deadline: Option<i64>,
}

#[derive(Clone, Debug, Serialize)]
pub struct TextResult {
    pub claim: String,
    pub identity: TextIdentity,
    pub route: Option<(Addr, u64)>,
}

impl Book {
    pub fn reset_native(mut self) -> Self {
        for seat in self.seats.values_mut() {
            if let Some(n) = seat.native.as_mut() {
                n.synced = seat.me == seat.room.owner && seat.state == State::Active;
                n.requested = false;
            }
        }
        self
    }
    pub fn has_space(&self) -> bool {
        self.seats
            .values()
            .filter(|s| s.native.is_some() && matches!(s.state, State::Invited | State::Active))
            .count()
            < 128
    }
}
