//! 内网通 reverse file connections (X_REVERSE_FILE_REQ, 1019).
//!
//! As a receiver that cannot reach the sender's file port, we pick a task
//! number, send it in 1019 and wait for the sender to dial our file listener
//! with a kind 100 hello naming it. As a sender, a 1019 makes us dial the
//! receiver's reverse port once and serve the request that follows.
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
use tokio::{net::TcpStream, sync::oneshot, time::timeout};

/// How long a receiver waits for the sender to dial back.
pub(crate) const WAIT: Duration = Duration::from_secs(10);
/// How long a sender tries to reach the receiver's reverse port.
pub(crate) const DIAL: Duration = Duration::from_secs(5);
/// How long a receiver tries the sender's file port before asking it to
/// dial back. 内网通 asks about a second after a refused connect.
pub(crate) const DIRECT: Duration = Duration::from_secs(4);
/// Pending tickets and outgoing dials, each.
const LIMIT: usize = 16;

#[derive(Default)]
struct Pending {
    next: u64,
    tickets: HashMap<u64, (Ipv4Addr, oneshot::Sender<TcpStream>)>,
}

#[derive(Clone, Default)]
pub(crate) struct Reverse {
    pending: Arc<Mutex<Pending>>,
    dials: Arc<AtomicUsize>,
}

/// Our side of one 1019. Dropping it withdraws the task number.
pub(crate) struct Ticket {
    pub task: u64,
    pub stream: oneshot::Receiver<TcpStream>,
    pending: Arc<Mutex<Pending>>,
}
impl Drop for Ticket {
    fn drop(&mut self) {
        lock(&self.pending).tickets.remove(&self.task);
    }
}

/// One outgoing dial slot, released on drop.
pub(crate) struct Dial(Arc<AtomicUsize>);
impl Drop for Dial {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

fn lock(m: &Mutex<Pending>) -> std::sync::MutexGuard<'_, Pending> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl Reverse {
    /// A fresh task number for `ip`. 内网通 uses a counter. Start from a
    /// random point so a restarted process does not reuse recent numbers.
    pub(crate) fn ticket(&self, ip: Ipv4Addr) -> Option<Ticket> {
        let mut p = lock(&self.pending);
        if p.tickets.len() >= LIMIT {
            return None;
        }
        if p.next == 0 {
            p.next = (uuid::Uuid::new_v4().as_u128() as u64 >> 34).max(1);
        }
        let task = p.next;
        p.next = p.next.wrapping_add(1).max(1);
        let (tx, stream) = oneshot::channel();
        p.tickets.insert(task, (ip, tx));
        Some(Ticket {
            task,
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
    pub(crate) fn deliver(&self, task: u64, ip: Ipv4Addr, stream: TcpStream) -> bool {
        let mut p = lock(&self.pending);
        if !p.tickets.get(&task).is_some_and(|(i, _)| *i == ip) {
            return false;
        }
        let (_, tx) = p.tickets.remove(&task).unwrap();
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

/// What a receiver needs to ask a sender to dial back.
pub(crate) struct Fallback {
    pub reverse: Reverse,
    pub ip: Ipv4Addr,
    /// Queue X_REVERSE_FILE_REQ with this task number on the session.
    pub ask: Box<dyn FnOnce(u64) -> bool + Send>,
    pub diagnostics: History,
}
impl Fallback {
    /// Ask once and wait for the matching hello. Any failure reports the
    /// original connect error, so the transfer fails as it did before.
    async fn dial_back(self, error: io::Error) -> io::Result<TcpStream> {
        let Some(mut ticket) = self.reverse.ticket(self.ip) else {
            return Err(error);
        };
        if !(self.ask)(ticket.task) {
            return Err(error);
        }
        self.diagnostics.record(Signal::ReverseRequested);
        match timeout(WAIT, &mut ticket.stream).await {
            Ok(Ok(stream)) => {
                self.diagnostics.record(Signal::ReverseConnected);
                Ok(stream)
            }
            _ => {
                self.diagnostics.record(Signal::ReverseFailed);
                Err(error)
            }
        }
    }
}

/// Connect to a sender's file port. If that fails and the sender published
/// a reverse port, ask it to dial back instead.
pub(crate) async fn connect(
    bind: Ipv4Addr,
    addr: Addr,
    fallback: Option<Fallback>,
) -> io::Result<TcpStream> {
    let Some(fallback) = fallback else {
        return secure::connect(bind, addr).await;
    };
    let error = match timeout(DIRECT, secure::connect(bind, addr)).await {
        Ok(Ok(stream)) => return Ok(stream),
        Ok(Err(error)) => error,
        Err(_) => io::ErrorKind::TimedOut.into(),
    };
    fallback.dial_back(error).await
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
        let r = Reverse::default();
        let ip = Ipv4Addr::new(192, 0, 2, 7);
        let other = Ipv4Addr::new(192, 0, 2, 8);
        let mut a = r.ticket(ip).unwrap();
        let b = r.ticket(ip).unwrap();
        assert_ne!(a.task, b.task);
        assert!(a.task != 0 && b.task != 0);
        assert!(r.expects(ip) && !r.expects(other));
        assert!(!r.deliver(a.task, other, pair().await));
        assert!(!r.deliver(a.task + 1000, ip, pair().await));
        assert!(r.deliver(a.task, ip, pair().await));
        assert!(!r.deliver(a.task, ip, pair().await));
        (&mut a.stream).await.unwrap();
        drop(b);
        assert!(!r.expects(ip));
    }

    #[test]
    fn pending_tickets_and_dials_are_capped() {
        let r = Reverse::default();
        let ip = Ipv4Addr::new(192, 0, 2, 7);
        let held: Vec<_> = (0..LIMIT).map(|_| r.ticket(ip).unwrap()).collect();
        assert!(r.ticket(ip).is_none());
        drop(held);
        assert!(r.ticket(ip).is_some());
        let dials: Vec<_> = (0..LIMIT).map(|_| r.dial().unwrap()).collect();
        assert!(r.dial().is_none());
        drop(dials);
        assert!(r.dial().is_some());
    }
}
