//! One connection: an engine, the journal writer and the dispatcher, started
//! and stopped in a fixed order. Clients only adapt the notices to their UI.
//!
//! The engine emits from inside its actor loop and must never wait there, so
//! the engine → writer channel is unbounded: a bounded channel would either
//! block the actor (stalling every socket) or drop events that the journal
//! must persist. [`Session::backlog`] reports how far the writer lags behind.
use crate::{Delivery, Error, Events, Handoffs, Result, Roster};
use std::{
    future::Future,
    net::SocketAddrV4,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};
use tokio::{
    sync::{mpsc, oneshot},
    task::JoinHandle,
};
use utalk_core::{
    Config, Event, Handle, Stage,
    rooms::Book,
    secure::{self, Identity, Policy},
};
use utalk_storage::{
    History,
    journal::{Journal, Notice},
};

/// Receives the session's persisted changes in journal order, on the writer task.
pub trait Sink: Send + 'static {
    /// Once, before the first notice. The handle is valid until [`Sink::stopped`].
    fn started(&mut self, _handle: &Handle) {}
    /// Every persisted change exactly as journaled, before delivery reacts to it.
    fn observe(&mut self, _notice: &Notice) {}
    /// A change to show. Revisions arrive as one [`Notice::Revised`] per message.
    fn publish(&mut self, _notice: &Notice) -> impl Future<Output = ()> + Send {
        async {}
    }
    /// After the dispatcher has seen a published notice.
    fn delivered(&mut self, _notice: &Notice) -> impl Future<Output = ()> + Send {
        async {}
    }
    /// The queued outgoing work of a thread changed.
    fn outbox_changed(&mut self, _key: &str) {}
    /// The engine has stopped and no notice follows. Delivery is still shutting down.
    fn stopped(&mut self) {}
}

impl Sink for () {}

impl<A: Sink, B: Sink> Sink for (A, B) {
    fn started(&mut self, handle: &Handle) {
        self.0.started(handle);
        self.1.started(handle);
    }
    fn observe(&mut self, notice: &Notice) {
        self.0.observe(notice);
        self.1.observe(notice);
    }
    async fn publish(&mut self, notice: &Notice) {
        self.0.publish(notice).await;
        self.1.publish(notice).await;
    }
    async fn delivered(&mut self, notice: &Notice) {
        self.0.delivered(notice).await;
        self.1.delivered(notice).await;
    }
    fn outbox_changed(&mut self, key: &str) {
        self.0.outbox_changed(key);
        self.1.outbox_changed(key);
    }
    fn stopped(&mut self) {
        self.0.stopped();
        self.1.stopped();
    }
}

pub enum Transport {
    /// Signed uTalk sessions alongside classic and native peers.
    Secure(Identity),
    /// Only the native client protocol, without a uTalk identity.
    NativeOnly,
}

/// A local echo engine. The session targets it, stops it on close, and
/// sends it the session's address once the session is listening.
pub struct Echo {
    pub handle: Handle,
    pub ready: oneshot::Sender<SocketAddrV4>,
}

pub struct Options {
    pub config: Config,
    pub transport: Transport,
    /// The rooms this session joins. Its roster seeds group delivery.
    pub book: Book,
    pub policy: Policy,
    /// Fingerprint of the local echo identity, never a delivery recipient.
    pub bot: String,
    pub echo: Option<Echo>,
    /// Announce the stored status, signature and photo.
    pub publish_card: bool,
    /// The profile's handoff locks, shared with work outside the session.
    pub handoffs: Handoffs,
}

/// Events queued between the engine and the writer.
#[derive(Default)]
struct Backlog {
    pending: AtomicUsize,
    peak: AtomicUsize,
}

impl Backlog {
    fn queued(&self) {
        let n = self.pending.fetch_add(1, Ordering::Relaxed) + 1;
        self.peak.fetch_max(n, Ordering::Relaxed);
    }
    fn taken(&self) {
        self.pending.fetch_sub(1, Ordering::Relaxed);
    }
}

pub struct Session {
    node: Handle,
    echo: Option<Handle>,
    delivery: Delivery,
    writer: Option<JoinHandle<Result<()>>>,
    backlog: Arc<Backlog>,
}

impl Session {
    pub async fn start(
        options: Options,
        history: History,
        events: impl Events,
        sink: impl Sink,
    ) -> Result<Self> {
        let Options {
            mut config,
            transport,
            book,
            policy,
            bot,
            echo,
            publish_card,
            handoffs,
        } = options;
        let roster = Roster::from(&book);
        if let Some(echo) = &echo {
            config.targets.push(echo.handle.addr());
        }
        let backlog = Arc::new(Backlog::default());
        let (tx, rx) = mpsc::unbounded_channel();
        let queued = backlog.clone();
        let emit = move |event| {
            queued.queued();
            if tx.send(event).is_err() {
                queued.taken();
            }
        };
        let started = match transport {
            Transport::Secure(identity) => {
                secure::start(config, book, identity, policy, emit).await
            }
            Transport::NativeOnly => {
                utalk_core::start_native_only(config, book, policy, emit).await
            }
        };
        let node = match started {
            Ok(node) => node,
            Err(e) => {
                if let Some(echo) = echo {
                    let _ = echo.handle.stop().await;
                }
                return Err(e.into());
            }
        };
        if let Ok(limits) = history.transfer_limits().await {
            let _ = node.set_transfer_limits(limits).await;
        }
        if publish_card && let Ok((status, sign, photo)) = history.own_card().await {
            let _ = node.update_card(status, sign, photo).await;
        }
        let echo = echo.map(|echo| {
            let _ = echo.ready.send(node.addr());
            echo.handle
        });
        let journal = Journal::new(history.clone(), echo.as_ref().map(Handle::addr));
        let delivery = Delivery::start(history, node.clone(), bot, roster, handoffs, events);
        let writer = tokio::spawn(write_events(
            node.clone(),
            journal,
            rx,
            delivery.clone(),
            sink,
            backlog.clone(),
        ));
        let mut session = Self {
            node,
            echo,
            delivery,
            writer: Some(writer),
            backlog,
        };
        if let Err(e) = session.node.discover().await {
            let _ = session.close().await;
            return Err(e.into());
        }
        Ok(session)
    }

    pub fn node(&self) -> &Handle {
        &self.node
    }

    pub fn echo(&self) -> Option<&Handle> {
        self.echo.as_ref()
    }

    pub fn delivery(&self) -> &Delivery {
        &self.delivery
    }

    /// Engine events not yet journaled, and the most ever queued at once.
    pub fn backlog(&self) -> (usize, usize) {
        (
            self.backlog.pending.load(Ordering::Relaxed),
            self.backlog.peak.load(Ordering::Relaxed),
        )
    }

    /// Stop delivery, then the engines; drain and finish the journal. Every
    /// event emitted before this returns is persisted. Later calls do nothing.
    pub async fn close(&mut self) -> Result<()> {
        let Some(writer) = self.writer.take() else {
            return Ok(());
        };
        // Invalidate unsubmitted work before the actor stops accepting it.
        self.delivery.stop();
        let result = self.node.stop().await;
        if let Some(bot) = self.echo.take() {
            let _ = bot.stop().await;
        }
        // Stopping the network drops the last sender. Drain all queued messages
        // before another session opens or the runtime exits.
        writer
            .await
            .map_err(|e| Error::Io(std::io::Error::other(e)))??;
        result.map_err(Error::from)
    }
}

/// Journal is the single source of ordered, persisted changes. Wakeups
/// schedule service work without waiting on a remote recipient here.
async fn write_events(
    handle: Handle,
    mut journal: Journal,
    mut rx: mpsc::UnboundedReceiver<Event>,
    delivery: Delivery,
    mut sink: impl Sink,
    backlog: Arc<Backlog>,
) -> Result<()> {
    sink.started(&handle);
    while let Some(event) = rx.recv().await {
        backlog.taken();
        let mut notice = match journal.push(event).await {
            Ok(Some(notice)) => notice,
            Ok(None) => continue,
            Err(e) => Notice::Warning {
                detail: format!("本地记录写入失败，消息可能不完整。{e}"),
            },
        };
        sink.observe(&notice);
        delivery.wake_recalled_forwards(&notice).await;
        if let Notice::Revisions { key, messages } = notice {
            if !key.starts_with("room:") && messages.iter().any(|m| m.recalled) {
                delivery.text_committed(&key);
                sink.outbox_changed(&key);
            }
            for message in messages {
                sink.publish(&Notice::Revised {
                    key: key.clone(),
                    message,
                })
                .await;
            }
            continue;
        }
        sink.publish(&notice).await;
        delivery.observe_mut(&mut notice);
        if let Notice::Transfer { key, item } = &notice
            && item.outgoing
            && !matches!(
                item.stage,
                Stage::Queued | Stage::Waiting | Stage::Transferring
            )
        {
            sink.outbox_changed(key);
        }
        sink.delivered(&notice).await;
    }
    sink.stopped();
    delivery.shutdown().await;
    journal.finish().await.map_err(Error::from)
}
