//! Application operations shared by desktop, bridge and command-line clients.
pub mod routing;

#[cfg(feature = "history")]
pub mod compose;
#[cfg(feature = "history")]
mod error;
#[cfg(feature = "history")]
pub use error::{Error, Result};
#[cfg(feature = "history")]
pub mod attachments;
#[cfg(feature = "history")]
mod delivery;
#[cfg(feature = "history")]
pub mod group_jobs;
#[cfg(feature = "history")]
pub mod outbox;
#[cfg(feature = "history")]
pub mod outgoing;
#[cfg(feature = "history")]
mod queue;
#[cfg(feature = "history")]
pub use queue::Handoffs;
#[cfg(feature = "history")]
pub mod recall;
#[cfg(feature = "history")]
pub mod room_text;
#[cfg(feature = "history")]
mod roster;
#[cfg(feature = "history")]
pub mod session;
#[cfg(feature = "history")]
pub use delivery::{Delivery, Events};
#[cfg(feature = "history")]
pub use roster::Roster;
#[cfg(feature = "history")]
pub use session::{Session, Sink};
#[cfg(all(test, feature = "history"))]
mod delivery_tests;
