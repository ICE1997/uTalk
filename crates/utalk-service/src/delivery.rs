//! A dispatcher belongs to exactly one engine session. The journal hands it
//! lightweight wakeups; task bodies and permissions are read at dispatch time.
use std::sync::{Arc, Mutex};
use tokio::sync::watch;
use utalk_core::{Handle, Peer, secure::Policy};
use utalk_storage::{History, journal::Notice};

use crate::{
    Error, Result, outbox,
    queue::Queue,
    roster::{self, Roster},
};

pub trait Events: Send + Sync + 'static {
    fn policy(&self) -> Policy;
    fn image_directory(&self) -> Option<std::path::PathBuf> {
        None
    }
    fn notice(&self, notice: Notice);
    fn changed(&self, key: &str);
}

pub(crate) struct Context {
    pub db: History,
    pub handle: Handle,
    pub events: Box<dyn Events>,
    pub bot: String,
    stop: watch::Sender<bool>,
}

impl Context {
    pub fn stopping(&self) -> bool {
        *self.stop.borrow() || self.handle.needs_rebind()
    }

    pub async fn cancelled(&self) {
        let mut flag = self.stop.subscribe();
        let _ = flag.wait_for(|v| *v).await;
    }

    pub fn authorize(&self, key: &str, p: &Peer) -> Result<()> {
        if self.stopping() {
            return Err(Error::Reconnecting);
        }
        outbox::check_recipient(&self.events.policy(), &self.bot, key, p)
    }

    pub fn warn(&self, err: impl std::fmt::Display) {
        self.events.notice(Notice::Warning {
            detail: err.to_string(),
        });
    }
}

#[derive(Default)]
struct Presence {
    direct: outbox::Routes,
    roster: Roster,
}

const DIRECT_WORKERS: usize = 4;
const ROOM_WORKERS: usize = 2;

struct Inner {
    context: Arc<Context>,
    presence: Mutex<Presence>,
    direct: Queue<String, outbox::Batch>,
    rooms: Queue<String, roster::Batch>,
}

#[derive(Clone)]
pub struct Delivery(Arc<Inner>);

impl Delivery {
    pub fn start(
        db: History,
        handle: Handle,
        bot: String,
        roster: Roster,
        events: impl Events,
    ) -> Self {
        let context = Arc::new(Context {
            db,
            handle,
            events: Box::new(events),
            bot,
            stop: watch::channel(false).0,
        });
        let direct = context.clone();
        let rooms = context.clone();
        Self(Arc::new(Inner {
            presence: Mutex::new(Presence {
                roster,
                ..Default::default()
            }),
            direct: Queue::new(DIRECT_WORKERS, move |key, batch| {
                outbox::run(direct.clone(), key, batch)
            }),
            rooms: Queue::new(ROOM_WORKERS, move |key, batch| {
                roster::run(rooms.clone(), key, batch)
            }),
            context,
        }))
    }

    /// Called in journal order. Never waits for disk, an actor or a network response.
    pub fn observe_mut(&self, notice: &mut Notice) {
        let inner = &self.0;
        if let Notice::Message { key, message, .. } | Notice::Revised { key, message, .. } = notice
            && key.starts_with("room:")
            && message.status.is_some()
            && message.transfer.is_none()
        {
            inner.context.events.changed(key);
        }
        if let Notice::Room { seat } = notice {
            inner.context.events.changed(&seat.key());
        }
        let mut current = inner.presence.lock().unwrap();
        let stopping = *inner.context.stop.borrow();
        if !stopping {
            match notice {
                Notice::Online { key, peer } => current.direct.online(&inner.direct, key, peer),
                Notice::Offline { key, .. } => current.direct.offline(key),
                _ => {}
            }
        }
        current.roster.observe(&inner.rooms, notice, stopping);
    }

    /// A presence event can win the race with the SQLite commit. Resolve the
    /// live route AFTER insertion and restrict file wakeups to the new IDs.
    pub fn text_committed(&self, key: &str) {
        self.0
            .presence
            .lock()
            .unwrap()
            .direct
            .wake(&self.0.direct, key, true, &[]);
    }

    pub fn files_committed(&self, key: &str, ids: &[i64]) {
        self.0
            .presence
            .lock()
            .unwrap()
            .direct
            .wake(&self.0.direct, key, false, ids);
    }

    pub async fn submit(&self, key: &str, expected: &Peer, id: i64) -> Result<()> {
        let inner = &self.0;
        let rx = inner
            .presence
            .lock()
            .unwrap()
            .direct
            .manual(&inner.direct, key, expected, id)?;
        rx.await
            .map_err(|_| Error::Invalid("连接中断或对方已离线"))?
    }

    /// Invalidate unsubmitted work before stopping the actor. Do not abort
    /// in-flight claims: their network result must be reconciled exactly once.
    pub fn stop(&self) {
        self.0.context.stop.send_replace(true);
        self.0.direct.close();
    }

    #[cfg(test)]
    pub(crate) async fn idle(&self) {
        tokio::join!(self.0.direct.idle(), self.0.rooms.idle());
    }

    pub async fn shutdown(&self) {
        self.stop();
        tokio::join!(self.0.direct.join(), self.0.rooms.join());
    }
}
