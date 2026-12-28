//! One ledger owns both acknowledgement correlation and retry deadlines.
//! A native message has a deadline but cannot be retransmitted as IPMsg.
use crate::{Addr, Event, Signal, diagnostics, net_errors::transient, nwt_text};
use std::{collections::HashMap, time::Duration};
use tokio::task::AbortHandle;
use tokio::{net::UdpSocket, sync::oneshot, time::Instant};

const CAPACITY: usize = 256;
const RETRY: Duration = Duration::from_millis(800);

enum Delivery {
    Datagram {
        bytes: Vec<u8>,
        next: Instant,
        retries: u8,
    },
    Secure(AbortHandle),
    Native {
        deadline: Instant,
    },
}

struct Pending {
    delivery: Delivery,
    receipt: Option<oneshot::Sender<()>>,
    room: Option<(String, String)>,
}

#[derive(Default)]
pub(crate) struct Receipts {
    entries: HashMap<(Addr, u64), Pending>,
}

impl Receipts {
    pub(crate) fn full(&self) -> bool {
        self.entries.len() >= CAPACITY
    }

    fn insert(&mut self, addr: Addr, id: u64, delivery: Delivery) {
        self.entries.insert(
            (addr, id),
            Pending {
                delivery,
                receipt: None,
                room: None,
            },
        );
    }

    pub(crate) fn native(&mut self, addr: Addr, id: u64) {
        self.insert(
            addr,
            id,
            Delivery::Native {
                deadline: Instant::now() + nwt_text::RECEIPT_WAIT,
            },
        );
    }

    pub(super) fn sent(&mut self, addr: Addr, id: u64, task: Option<AbortHandle>, bytes: Vec<u8>) {
        let delivery = match task {
            Some(job) => Delivery::Secure(job),
            None => Delivery::Datagram {
                bytes,
                next: Instant::now() + RETRY,
                retries: 2,
            },
        };
        self.insert(addr, id, delivery);
    }

    pub(super) fn track(&mut self, addr: Addr, id: u64, receipt: oneshot::Sender<()>) {
        if let Some(p) = self.entries.get_mut(&(addr, id)) {
            p.receipt = Some(receipt);
        }
    }

    pub(crate) fn set_room(&mut self, addr: Addr, id: u64, room: (String, String)) {
        if let Some(p) = self.entries.get_mut(&(addr, id)) {
            p.room = Some(room);
        }
    }

    pub(crate) fn forget(&mut self, addr: Addr, id: u64) {
        self.entries.remove(&(addr, id));
    }

    fn resolve(
        &mut self,
        addr: Addr,
        id: u64,
        delivered: bool,
        accepts: impl FnOnce(&Delivery) -> bool,
    ) -> bool {
        use std::collections::hash_map::Entry;
        let Entry::Occupied(entry) = self.entries.entry((addr, id)) else {
            return false;
        };
        if !accepts(&entry.get().delivery) {
            return false;
        }
        let pending = entry.remove();
        if let Some(tx) = pending.receipt
            && delivered
        {
            let _ = tx.send(());
        }
        true
    }

    pub(crate) fn resolve_native(&mut self, addr: Addr, id: u64, delivered: bool) -> bool {
        self.resolve(addr, id, delivered, |delivery| {
            matches!(delivery, Delivery::Native { .. })
        })
    }

    pub(super) fn acknowledge_udp(&mut self, addr: Addr, id: u64) -> bool {
        self.resolve(addr, id, true, |delivery| {
            matches!(delivery, Delivery::Datagram { .. })
        })
    }

    pub(crate) fn resolve_secure(&mut self, addr: Addr, id: u64, delivered: bool) -> bool {
        self.resolve(addr, id, delivered, |delivery| {
            matches!(delivery, Delivery::Secure(_))
        })
    }

    fn expire_where(&mut self, matches: impl Fn(Addr, &Pending) -> bool, emit: &dyn Fn(Event)) {
        self.entries.retain(|&(addr, id), pending| {
            if !matches(addr, pending) {
                return true;
            }
            if let Delivery::Secure(task) = &pending.delivery {
                task.abort();
            }
            emit(Event::Timeout { addr, id });
            false
        })
    }

    pub(crate) fn offline(&mut self, addr: Addr, emit: &dyn Fn(Event)) {
        self.expire_where(|to, _| to == addr, emit);
    }

    pub(crate) fn disable_ipmsg(&mut self, addr: Addr, emit: &dyn Fn(Event)) {
        self.expire_where(
            |to, p| to == addr && !matches!(p.delivery, Delivery::Native { .. }),
            emit,
        );
    }

    pub(crate) fn disable_native(&mut self, target: Option<Addr>, emit: &dyn Fn(Event)) {
        self.expire_where(
            |to, p| target.is_none_or(|a| a == to) && matches!(p.delivery, Delivery::Native { .. }),
            emit,
        );
    }

    pub(crate) fn revoke_rooms(
        &mut self,
        revoked: impl Fn(&(String, String)) -> bool,
        emit: &dyn Fn(Event),
    ) {
        self.expire_where(|_, p| p.room.as_ref().is_some_and(&revoked), emit);
    }

    pub(super) async fn poll(
        &mut self,
        now: Instant,
        socket: Option<&UdpSocket>,
        diagnostics: &diagnostics::History,
        emit: &(dyn Fn(Event) + Send + Sync),
    ) {
        let mut failed = Vec::new();
        for (&key, pending) in &mut self.entries {
            match &mut pending.delivery {
                Delivery::Secure(_) => continue,
                Delivery::Native { deadline } if *deadline <= now => {
                    diagnostics.record(Signal::ReceiptTimeout);
                    failed.push(key);
                }
                Delivery::Datagram {
                    bytes,
                    next,
                    retries,
                } if *next <= now => {
                    // A transient send error (peer briefly unreachable) spends
                    // a retry like a lost datagram; only other errors give up.
                    let sent = match socket {
                        Some(socket) if *retries != 0 => match socket.send_to(bytes, key.0).await {
                            Ok(_) => true,
                            Err(e) => transient(&e),
                        },
                        _ => false,
                    };
                    if sent {
                        *retries -= 1;
                        *next = now + RETRY;
                    } else {
                        failed.push(key);
                    }
                }
                _ => {}
            }
        }
        for (addr, id) in failed {
            self.forget(addr, id);
            emit(Event::Timeout { addr, id });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::{Ipv4Addr, SocketAddr};
    use tokio::sync::mpsc;

    #[tokio::test]
    async fn receipts_are_bound_to_peer_and_transport_and_delivered_once() {
        let a = Addr::new(Ipv4Addr::LOCALHOST, 4100);
        let b = Addr::new(Ipv4Addr::LOCALHOST, 4101);
        let mut out = Receipts::default();
        out.native(a, 1);
        out.sent(b, 1, None, vec![42]);
        let (tx, rx) = oneshot::channel();
        out.track(a, 1, tx);
        assert!(!out.acknowledge_udp(a, 1));
        assert!(!out.resolve_native(b, 1, true));
        assert!(out.resolve_native(a, 1, true));
        rx.await.unwrap();
        assert!(!out.resolve_native(a, 1, true));
        assert!(out.acknowledge_udp(b, 1));
    }

    #[tokio::test(start_paused = true)]
    async fn native_has_one_deadline_datagrams_retry_twice_and_secure_waits_for_job() {
        let socket = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        let SocketAddr::V4(addr) = socket.local_addr().unwrap() else {
            unreachable!()
        };
        let mut out = Receipts::default();
        let job = tokio::spawn(std::future::pending::<()>());
        out.native(addr, 1);
        out.sent(addr, 2, None, vec![42]);
        out.sent(addr, 3, Some(job.abort_handle()), vec![66]);
        let (tx, mut rx) = mpsc::unbounded_channel();
        let emit = |event| tx.send(event).unwrap();
        let diagnostics = diagnostics::History::default();
        let start = Instant::now();
        for tick in 1..=3 {
            out.poll(start + RETRY * tick, Some(&socket), &diagnostics, &emit)
                .await;
            if tick < 3 {
                let mut buf = [0u8; 1];
                socket.recv_from(&mut buf).await.unwrap();
                assert_eq!(buf, [42]);
            }
        }
        out.poll(
            start + nwt_text::RECEIPT_WAIT,
            Some(&socket),
            &diagnostics,
            &emit,
        )
        .await;
        let mut ids = vec![];
        while let Ok(Event::Timeout { id, .. }) = rx.try_recv() {
            ids.push(id);
        }
        ids.sort();
        assert_eq!(ids, [1, 2]);
        assert!(!out.acknowledge_udp(addr, 3));
        assert!(out.resolve_secure(addr, 3, true));
        job.abort();
    }
}
