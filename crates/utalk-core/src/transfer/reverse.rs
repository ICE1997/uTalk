//! 内网通 reverse connections (X_REVERSE_FILE_REQ 1019, X_REVERSE_FOLDER_REQ
//! 1020).
//!
//! Files: the receiver connects. As a receiver that cannot reach the sender's
//! file port, we pick a task number, send it in 1019 and wait for the sender
//! to dial our listener with a kind 100 hello naming it. As a sender, a 1019
//! makes us dial the receiver's reverse port once and serve the request that
//! follows.
//!
//! Folders: the sender connects. As a sender that cannot reach the
//! receiver's folder port, we send 1020 with the folder's TASK_ID and wait
//! for a family 2 kind 100 hello naming it. As a receiver, a 1020 makes us
//! dial the sender's folder reverse port, send that hello and read the
//! sender's usual folder hello.
//!
//! uTalk peers that announce `reverse/1` use the same tickets for their
//! pulls. The request travels as a UDP `Body::Reverse`, the dial-back is a
//! secure connection whose first message repeats it, so `S` is the opened
//! channel there. See `transfer::secure_reverse`.
//!
//! Every ticket is bound to the IP it was issued for.
use crate::{Addr, Signal, diagnostics::History, secure};
use std::io;
use std::{
    collections::HashMap,
    net::Ipv4Addr,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};
use tokio::{
    net::TcpStream,
    sync::oneshot,
    time::{sleep, timeout},
};

/// How long a receiver waits for the sender to dial back.
pub(crate) const WAIT: Duration = Duration::from_secs(10);
/// How long a sender tries to reach the receiver's reverse port.
pub(crate) const DIAL: Duration = Duration::from_secs(5);
/// How long the direct attempt may run once a fallback exists. It keeps
/// running while the reverse request is out; whichever connects first wins.
pub(crate) const DIRECT: Duration = Duration::from_secs(10);
/// How long the direct attempt runs alone before we also ask for a reverse
/// connection. A refused connect asks at once. A dropped SYN is retried
/// after about a second, so a LAN connect that has not finished by now is
/// probably silently filtered. 内网通 asks about a second after a refusal.
pub(crate) const HEDGE: Duration = Duration::from_millis(1500);
/// Pending tickets and outgoing dials, each.
const LIMIT: usize = 16;

/// What a dialed-back stream must name.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Key {
    /// Our own task number for a file pull.
    File(u64),
    /// The folder's TASK_ID from its 1013.
    Folder(String),
}

struct Pending<S> {
    next: u64,
    tickets: HashMap<Key, (Ipv4Addr, oneshot::Sender<S>)>,
}

/// Tickets and dial slots for one kind of stream `S`.
pub(crate) struct Reverse<S = TcpStream> {
    pending: Arc<Mutex<Pending<S>>>,
    dials: Arc<AtomicUsize>,
}
impl<S> Default for Reverse<S> {
    fn default() -> Self {
        Self {
            pending: Arc::new(Mutex::new(Pending {
                next: 0,
                tickets: HashMap::new(),
            })),
            dials: Default::default(),
        }
    }
}
impl<S> Clone for Reverse<S> {
    fn clone(&self) -> Self {
        Self {
            pending: self.pending.clone(),
            dials: self.dials.clone(),
        }
    }
}

/// Our side of one 1019 or 1020. Dropping it withdraws the key.
pub(crate) struct Ticket<S = TcpStream> {
    pub key: Key,
    pub stream: oneshot::Receiver<S>,
    pending: Arc<Mutex<Pending<S>>>,
}
impl<S> Drop for Ticket<S> {
    fn drop(&mut self) {
        lock(&self.pending).tickets.remove(&self.key);
    }
}

/// One outgoing dial slot, released on drop.
pub(crate) struct Dial(Arc<AtomicUsize>);
impl Drop for Dial {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

fn lock<S>(m: &Mutex<Pending<S>>) -> std::sync::MutexGuard<'_, Pending<S>> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl<S> Reverse<S> {
    /// A fresh file task number for `ip`. 内网通 uses a counter. Start from
    /// a random point so a restarted process does not reuse recent numbers.
    pub(crate) fn ticket(&self, ip: Ipv4Addr) -> Option<Ticket<S>> {
        let mut p = lock(&self.pending);
        if p.next == 0 {
            p.next = (uuid::Uuid::new_v4().as_u128() as u64 >> 34).max(1);
        }
        let task = p.next;
        p.next = p.next.wrapping_add(1).max(1);
        drop(p);
        self.issue(Key::File(task), ip)
    }

    /// A ticket for the folder `task` sent to `ip`. One at a time per task.
    pub(crate) fn folder_ticket(&self, ip: Ipv4Addr, task: &str) -> Option<Ticket<S>> {
        self.issue(Key::Folder(task.to_owned()), ip)
    }

    fn issue(&self, key: Key, ip: Ipv4Addr) -> Option<Ticket<S>> {
        let mut p = lock(&self.pending);
        if p.tickets.len() >= LIMIT || p.tickets.contains_key(&key) {
            return None;
        }
        let (tx, stream) = oneshot::channel();
        p.tickets.insert(key.clone(), (ip, tx));
        Some(Ticket {
            key,
            stream,
            pending: self.pending.clone(),
        })
    }

    /// Whether a hello from `ip` could match a ticket.
    pub(crate) fn expects(&self, ip: Ipv4Addr) -> bool {
        lock(&self.pending).tickets.values().any(|(i, _)| *i == ip)
    }

    /// Hand a dialed-back stream to its ticket. Only the IP the ticket was
    /// issued for can claim it, and only once.
    pub(crate) fn deliver(&self, key: &Key, ip: Ipv4Addr, stream: S) -> bool {
        let mut p = lock(&self.pending);
        if !p.tickets.get(key).is_some_and(|(i, _)| *i == ip) {
            return false;
        }
        let (_, tx) = p.tickets.remove(key).unwrap();
        tx.send(stream).is_ok()
    }

    pub(crate) fn dial(&self) -> Option<Dial> {
        self.dials
            .try_update(Ordering::AcqRel, Ordering::Acquire, |n| {
                (n < LIMIT).then_some(n + 1)
            })
            .ok()
            .map(|_| Dial(self.dials.clone()))
    }
}

/// What a connecting side needs to ask its peer to dial back.
pub(crate) struct Fallback<S = TcpStream> {
    pub reverse: Reverse<S>,
    pub ip: Ipv4Addr,
    /// The folder TASK_ID, or None for a file pull with a fresh number.
    pub folder: Option<String>,
    /// Queue 1019 or 1020 for this key on the session.
    pub ask: Box<dyn FnOnce(&Key) -> bool + Send>,
    pub diagnostics: History,
}
impl<S> Fallback<S> {
    /// Take a ticket and queue the request. None if either fails.
    fn request(self) -> Option<(Ticket<S>, History)> {
        let ticket = match &self.folder {
            Some(task) => self.reverse.folder_ticket(self.ip, task),
            None => self.reverse.ticket(self.ip),
        }?;
        if !(self.ask)(&ticket.key) {
            return None;
        }
        self.diagnostics.record(Signal::ReverseRequested);
        Some((ticket, self.diagnostics))
    }
}

/// Connect to the peer's port. If that has not succeeded within [`HEDGE`],
/// or failed sooner, and the peer published a reverse port, also ask it to
/// dial back. The first stream wins. Every failure reports the direct
/// connect error, so the transfer fails as it did before. Bounded by
/// `max(DIRECT, HEDGE + WAIT)`.
pub(crate) async fn connect(
    bind: Ipv4Addr,
    addr: Addr,
    fallback: Option<Fallback>,
) -> io::Result<TcpStream> {
    let Some(fallback) = fallback else {
        return secure::connect(bind, addr).await;
    };
    race(secure::connect(bind, addr), fallback).await
}

/// [`connect`] for any stream: `direct` is the connect attempt and the
/// ticket yields what the peer's dial-back delivers.
pub(crate) async fn race<S>(
    direct: impl Future<Output = io::Result<S>>,
    fallback: Fallback<S>,
) -> io::Result<S> {
    let direct = async {
        timeout(DIRECT, direct)
            .await
            .unwrap_or_else(|_| Err(io::ErrorKind::TimedOut.into()))
    };
    tokio::pin!(direct);
    // The direct error once known. Until then the direct attempt runs on.
    let mut failed = tokio::select! {
        result = &mut direct => match result {
            Ok(stream) => return Ok(stream),
            Err(error) => Some(error),
        },
        () = sleep(HEDGE) => None,
    };
    let Some((mut ticket, diagnostics)) = fallback.request() else {
        return match failed {
            Some(error) => Err(error),
            None => direct.await,
        };
    };
    let wait = timeout(WAIT, &mut ticket.stream);
    tokio::pin!(wait);
    loop {
        if let Some(error) = failed {
            return match wait.await {
                Ok(Ok(stream)) => {
                    diagnostics.record(Signal::ReverseConnected);
                    Ok(stream)
                }
                _ => {
                    diagnostics.record(Signal::ReverseFailed);
                    Err(error)
                }
            };
        }
        tokio::select! {
            result = &mut direct => match result {
                Ok(stream) => {
                    // A late hello finds no ticket and is dropped.
                    diagnostics.record(Signal::ReverseDirect);
                    return Ok(stream);
                }
                Err(error) => failed = Some(error),
            },
            result = &mut wait => {
                if let Ok(Ok(stream)) = result {
                    diagnostics.record(Signal::ReverseConnected);
                    return Ok(stream);
                }
                diagnostics.record(Signal::ReverseFailed);
                return direct.await;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::net::TcpListener;

    async fn pair() -> TcpStream {
        let l = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        let s = TcpStream::connect(l.local_addr().unwrap()).await.unwrap();
        drop(l.accept().await.unwrap());
        s
    }

    #[tokio::test]
    async fn tickets_are_bound_to_one_ip_and_used_once() {
        let r: Reverse = Reverse::default();
        let ip = Ipv4Addr::new(192, 0, 2, 7);
        let other = Ipv4Addr::new(192, 0, 2, 8);
        let mut a = r.ticket(ip).unwrap();
        let b = r.ticket(ip).unwrap();
        let (Key::File(ta), Key::File(tb)) = (a.key.clone(), b.key.clone()) else {
            panic!()
        };
        assert_ne!(ta, tb);
        assert!(ta != 0 && tb != 0);
        assert!(r.expects(ip) && !r.expects(other));
        assert!(!r.deliver(&a.key, other, pair().await));
        assert!(!r.deliver(&Key::File(ta + 1000), ip, pair().await));
        assert!(r.deliver(&a.key, ip, pair().await));
        assert!(!r.deliver(&a.key, ip, pair().await));
        (&mut a.stream).await.unwrap();
        drop(b);
        assert!(!r.expects(ip));
        // A folder ticket names its task, once at a time, and never matches
        // a file number.
        let f = r.folder_ticket(ip, "{A1}").unwrap();
        assert!(r.folder_ticket(ip, "{A1}").is_none());
        assert!(!r.deliver(&Key::Folder("{A2}".into()), ip, pair().await));
        assert!(!r.deliver(&Key::Folder("{A1}".into()), other, pair().await));
        drop(f);
        assert!(r.folder_ticket(ip, "{A1}").is_some());
    }

    #[test]
    fn pending_tickets_and_dials_are_capped() {
        let r: Reverse = Reverse::default();
        let ip = Ipv4Addr::new(192, 0, 2, 7);
        let held: Vec<_> = (0..LIMIT).map(|_| r.ticket(ip).unwrap()).collect();
        assert!(r.ticket(ip).is_none());
        assert!(r.folder_ticket(ip, "x").is_none());
        drop(held);
        assert!(r.ticket(ip).is_some());
        let dials: Vec<_> = (0..LIMIT).map(|_| r.dial().unwrap()).collect();
        assert!(r.dial().is_none());
        drop(dials);
        assert!(r.dial().is_some());
    }

    use tokio::time::Instant;

    /// A fallback whose `ask` reports the key and when it was asked.
    fn asking(r: &Reverse, ip: Ipv4Addr) -> (Fallback, oneshot::Receiver<(Key, Instant)>) {
        let (tx, rx) = oneshot::channel();
        let fallback = Fallback {
            reverse: r.clone(),
            ip,
            folder: None,
            ask: Box::new(move |key| tx.send((key.clone(), Instant::now())).is_ok()),
            diagnostics: History::default(),
        };
        (fallback, rx)
    }

    fn signals(h: &History) -> Vec<Signal> {
        h.entries().into_iter().rev().map(|e| e.signal).collect()
    }

    // A connect that finishes before the hedge never asks.
    #[tokio::test(start_paused = true)]
    async fn a_quick_direct_connect_never_asks() {
        let stream = pair().await;
        let r: Reverse = Reverse::default();
        let (fallback, mut asked) = asking(&r, Ipv4Addr::LOCALHOST);
        let direct = async {
            sleep(Duration::from_millis(900)).await;
            Ok(stream)
        };
        race(direct, fallback).await.unwrap();
        assert!(asked.try_recv().is_err());
    }

    // Silent drop: the direct SYN goes nowhere. The request goes out at the
    // hedge and the dial-back wins while the direct attempt still runs.
    #[tokio::test(start_paused = true)]
    async fn a_silent_drop_asks_at_the_hedge_and_the_dial_back_wins() {
        let back = pair().await;
        let r: Reverse = Reverse::default();
        let ip = Ipv4Addr::LOCALHOST;
        let (mut fallback, asked) = asking(&r, ip);
        let history = History::default();
        fallback.diagnostics = history.clone();
        let start = Instant::now();
        let task = tokio::spawn(race(std::future::pending(), fallback));
        let (key, when) = asked.await.unwrap();
        assert_eq!(when - start, HEDGE);
        sleep(Duration::from_secs(2)).await;
        assert!(r.deliver(&key, ip, back));
        task.await.unwrap().unwrap();
        assert_eq!(Instant::now() - start, HEDGE + Duration::from_secs(2));
        assert_eq!(
            signals(&history),
            [Signal::ReverseRequested, Signal::ReverseConnected]
        );
    }

    // The direct attempt can still win after the request went out. The key
    // is withdrawn, so a late hello is dropped.
    #[tokio::test(start_paused = true)]
    async fn a_late_direct_connect_still_wins() {
        let stream = pair().await;
        let r: Reverse = Reverse::default();
        let ip = Ipv4Addr::LOCALHOST;
        let (mut fallback, asked) = asking(&r, ip);
        let history = History::default();
        fallback.diagnostics = history.clone();
        let direct = async {
            sleep(Duration::from_secs(3)).await;
            Ok(stream)
        };
        race(direct, fallback).await.unwrap();
        let (key, _) = asked.await.unwrap();
        assert!(!r.expects(ip));
        assert!(!r.deliver(&key, ip, pair().await));
        assert_eq!(
            signals(&history),
            [Signal::ReverseRequested, Signal::ReverseDirect]
        );
    }

    // A refusal asks at once and, with no dial-back, keeps the refusal.
    #[tokio::test(start_paused = true)]
    async fn a_refusal_asks_at_once_and_reports_the_refusal() {
        let r: Reverse = Reverse::default();
        let (fallback, asked) = asking(&r, Ipv4Addr::LOCALHOST);
        let start = Instant::now();
        let direct = async { Err(io::ErrorKind::ConnectionRefused.into()) };
        let error = race(direct, fallback).await.unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::ConnectionRefused);
        assert_eq!(asked.await.unwrap().1, start);
        assert_eq!(Instant::now() - start, WAIT);
    }

    // Nothing answers: bounded by the longer of the two attempts.
    #[tokio::test(start_paused = true)]
    async fn nothing_answering_is_bounded() {
        let r: Reverse = Reverse::default();
        let (fallback, _asked) = asking(&r, Ipv4Addr::LOCALHOST);
        let start = Instant::now();
        let error = race(std::future::pending(), fallback).await.unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::TimedOut);
        assert_eq!(Instant::now() - start, DIRECT.max(HEDGE + WAIT));
        assert!(!r.expects(Ipv4Addr::LOCALHOST));
    }
}
