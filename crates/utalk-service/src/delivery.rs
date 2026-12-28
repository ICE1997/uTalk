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
    /// The next row is grant-bound. A desktop worker cannot submit it.
    fn wake_mcp(&self) {}
}

pub(crate) struct Context {
    pub db: History,
    pub handoffs: crate::Handoffs,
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
        handoffs: crate::Handoffs,
        events: impl Events,
    ) -> Self {
        let context = Arc::new(Context {
            db,
            handoffs,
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

    /// The handoff locks this dispatcher shares with work outside it.
    pub fn handoffs(&self) -> &crate::Handoffs {
        &self.0.context.handoffs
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
        if let Notice::Revised { key, message } = notice
            && message.recalled
            && !key.starts_with("room:")
            && !*inner.context.stop.borrow()
        {
            self.text_committed(key);
            inner.context.events.changed(key);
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
    /// live route AFTER insertion. Never re-invite interrupted files on a local wake.
    pub fn text_committed(&self, key: &str) {
        self.0
            .presence
            .lock()
            .unwrap()
            .direct
            .wake(&self.0.direct, key);
    }

    pub fn files_committed(&self, key: &str, ids: &[i64]) {
        if !ids.is_empty() {
            self.text_committed(key);
        }
    }

    /// The storage triggers have already invalidated forwards of these
    /// messages. Their destinations may now have an entirely different head.
    pub async fn wake_recalled_forwards(&self, notice: &Notice) {
        let messages = match notice {
            Notice::Revised { message, .. } => std::slice::from_ref(message),
            Notice::Revisions { messages, .. } => messages,
            _ => return,
        };
        let ids: Vec<_> = messages
            .iter()
            .filter(|m| m.recalled)
            .map(|m| m.id)
            .collect();
        if ids.is_empty() {
            return;
        }
        let ctx = &self.0.context;
        match ctx.db.recalled_destinations(&ids).await {
            Ok(keys) => {
                for key in keys {
                    self.text_committed(&key);
                    ctx.events.changed(&key);
                }
            }
            Err(error) => ctx.warn(error),
        }
    }

    /// A live send arriving while an older document waits for its channel
    /// joins the same queue. Never enqueue after handing a message to the engine.
    pub async fn send_direct(
        &self,
        key: &str,
        peer: &Peer,
        text: String,
        reply: Option<i64>,
        allow_queue: bool,
    ) -> Result<()> {
        use crate::{compose::ReplyAccess, routing::DirectText};
        use utalk_storage::outbox::Entry;
        let ctx = &self.0.context;
        let _turn = ctx.handoffs.direct(key).await;
        ctx.authorize(key, peer)?;
        if ctx.db.has_pending(key).await? {
            if !allow_queue {
                return Err(Error::Invalid("请先处理该会话的待发消息"));
            }
            ctx.db
                .schedule_composition(key, peer, &[Entry::Text { text, reply }])
                .await?;
            ctx.events.changed(key);
            self.text_committed(key);
            return Ok(());
        }
        let quote = ReplyAccess::Local.reply(&ctx.db, key, reply).await?;
        ctx.authorize(key, peer)?;
        DirectText::new(peer, text, quote)
            .submit(&ctx.handle)
            .await?;
        Ok(())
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
