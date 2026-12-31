//! A session has one writer. Protocol handlers borrow only the state they need.
mod commands;
mod discovery;
mod groups;
mod incoming;
mod messaging;
mod outgoing;
mod peers;
mod receipts;
mod route;
mod runtime;
mod security;
mod startup;

pub(crate) use commands::{Action, Direct, ExpectedIdentity, Request, TextRoute, TextTracking};
pub(crate) use route::{Classic as ClassicRoute, Route};
#[cfg(test)]
pub(crate) use startup::start_classic_fixture;
pub(crate) use startup::{Services, launch};
pub use startup::{device_nickname, start, start_native_only, start_with, start_with_files};

use crate::{Config, Event, diagnostics, transfer};
pub(crate) use discovery::Discovery;
use groups::Groups;
use messaging::Messaging;
use peers::Peers;
use security::Security;
use std::sync::{Arc, atomic::AtomicBool};
use tokio::net::UdpSocket;
use utalk_protocol::Codec;

pub(crate) struct Engine {
    pub(crate) discovery: Discovery,
    pub(crate) peers: Peers,
    pub(crate) messaging: Messaging,
    pub(crate) groups: Groups,
    pub(crate) security: Security,
    pub(crate) pool: transfer::Pool,
    pub(crate) diagnostics: diagnostics::History,
    /// Shared with the tasks that ask a uTalk sender to dial back.
    pub(crate) socket: Option<Arc<UdpSocket>>,
    pub(crate) faulty: Arc<AtomicBool>,
    pub(crate) codec: Arc<dyn Codec>,
    pub(crate) cfg: Config,
    pub(crate) emit: Box<dyn Fn(Event) + Send + Sync>,
}
