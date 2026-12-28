//! Shared values. No networking, runtime, UI or database dependencies.
mod card;
mod delivery;
mod event;
pub mod faces;
pub mod folder;
mod group;
mod settings;
pub use delivery::{FileSnapshot, GroupPlan, GroupTarget};
pub use event::Event;
pub use settings::{Preferences, TransferLimits};
mod document;
mod seat;
pub use card::OwnCard;
pub use seat::{Classic, InvalidRecipients, Seat};
pub const MAX_RELATIVE_PATH: usize = 299;
mod message;
mod peer;
pub mod rooms;
mod transfer;

pub use document::{DocumentId, Quote, valid_id};
pub use message::{Message, Page, ReplyRef, Thread, TransferRecord};
pub use peer::{Charset, Client, NativeInfo, NativeStatus, Peer};
pub use transfer::{
    FileMeta, GroupShare, InvalidFileName, NativeImage, Stage, Transfer, TransferFailure,
};
