//! The actor is the only writer of session state. The select loop only
//! schedules work; protocol dispatch, request validation and receipts have
//! independent state transitions.
use super::*;
use std::ops::ControlFlow;
use tokio::net::TcpStream;

mod commands;
mod incoming;
mod outgoing;
mod receipts;
mod startup;

pub(crate) use commands::{Action, Direct, ExpectedIdentity, Request, TextRoute};
pub(crate) use receipts::Receipts;
#[cfg(test)]
pub(crate) use startup::start_classic_fixture;
pub(crate) use startup::{Services, launch};
pub use startup::{device_nickname, start, start_native_only, start_with, start_with_files};

const TICK: Duration = Duration::from_millis(100);
const UDP_BACKOFF: Duration = Duration::from_millis(100);
type Datagram = io::Result<(usize, SocketAddr)>;

// A deadline belongs to this socket only. Cancelling this future to handle
// another event neither drops the backoff nor restarts its duration.
async fn read_udp(
    socket: Option<&UdpSocket>,
    buf: &mut [u8],
    retry_at: Option<Instant>,
) -> Datagram {
    let Some(socket) = socket else {
        return std::future::pending().await;
    };
    if let Some(deadline) = retry_at
        && deadline > Instant::now()
    {
        tokio::time::sleep_until(deadline).await;
    }
    socket.recv_from(buf).await
}

async fn accept_tcp(listener: Option<&TcpListener>) -> io::Result<(TcpStream, SocketAddr)> {
    match listener {
        Some(listener) => listener.accept().await,
        None => std::future::pending().await,
    }
}

impl Engine {
    async fn run(mut self, mut rx: mpsc::Receiver<Request>) {
        let mut ticker = interval(TICK);
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let mut next_refresh = Instant::now() + REFRESH;
        let mut retry_at = None;
        let mut buf = [0u8; MAX_PACKET + 1];
        let mut native_buf = [0; utalk_protocol::nwt::SIZE + 1];
        let stop = loop {
            let listen = self.pool.listen();
            let native_listener = self.native.as_ref().and_then(|n| n.listener.as_ref());
            let native_socket = self.native.as_ref().map(|n| &n.socket);
            tokio::select! {
                request = rx.recv() => {
                    let Some(request) = request else { break None };
                    if let ControlFlow::Break(reply) = self.handle_request(request).await {
                        break Some(reply);
                    }
                }
                Ok((stream, SocketAddr::V4(remote))) = accept_tcp(native_listener), if listen => {
                    self.accept_native_header(stream, remote);
                }
                Ok((stream, _)) = accept_tcp(self.pool.listener.as_ref()), if listen && self.secure_jobs.len() < 128 => {
                    self.accept(stream);
                }
                Some(Ok(job)) = self.secure_jobs.join_next(), if !self.secure_jobs.is_empty() => {
                    self.secure_job(job).await;
                }
                Some(Ok(job)) = self.pool.jobs.join_next(), if !self.pool.jobs.is_empty() => {
                    self.job(job).await;
                }
                result = read_udp(native_socket, &mut native_buf, None) => {
                    self.native_datagram(result, &native_buf).await;
                }
                result = read_udp(self.socket.as_ref(), &mut buf, retry_at) => {
                    retry_at = self.ipmsg_datagram(result, &buf).await;
                }
                _ = ticker.tick() => self.maintain(&mut next_refresh).await,
            }
        };
        let result = self.shutdown().await;
        if let Some(reply) = stop {
            let _ = reply.send(result);
        }
    }

    fn accept_native_header(&mut self, stream: TcpStream, remote: Addr) {
        let avatar = self.card.image.is_some()
            && self
                .peers
                .values()
                .any(|(p, _)| p.native_chat && !p.changed && p.addr.ip() == remote.ip());
        self.pool.native_header(stream, *remote.ip(), avatar);
    }

    async fn native_datagram(&mut self, result: Datagram, buf: &[u8]) {
        match result {
            Ok((n, SocketAddr::V4(from))) => self.observe_nwt(from, &buf[..n]).await,
            Err(e) if e.kind() != io::ErrorKind::ConnectionReset => self.discovery_failed(),
            _ => {}
        }
    }

    async fn ipmsg_datagram(&mut self, result: Datagram, buf: &[u8]) -> Option<Instant> {
        match result {
            Ok((n, SocketAddr::V4(addr))) if self.valid_sender(addr) => {
                if let Ok(packet) = self.codec.decode(&buf[..n])
                    && let Err(e) = self.receive(addr, packet, false).await
                {
                    (self.emit)(Event::Warning {
                        detail: e.to_string(),
                    });
                }
            }
            Err(e) if e.kind() != io::ErrorKind::ConnectionReset => {
                if !self.faulty.swap(true, Ordering::Relaxed) {
                    (self.emit)(Event::Warning {
                        detail: e.to_string(),
                    });
                }
                return Some(Instant::now() + UDP_BACKOFF);
            }
            _ => {}
        }
        None
    }

    fn valid_sender(&self, addr: Addr) -> bool {
        !self.local.contains(&addr)
            && addr.port() != 0
            && !addr.ip().is_unspecified()
            && !addr.ip().is_multicast()
            && !addr.ip().is_broadcast()
    }

    async fn maintain(&mut self, next_refresh: &mut Instant) {
        self.poll_directory();
        if self.recovery.next.is_some_and(|t| Instant::now() >= t) && self.ensure_directory().await
        {
            self.announce_native().await;
        }
        self.progress();
        self.promote().await;
        let now = Instant::now();
        if now >= self.next_cleanup {
            self.next_cleanup = now + Duration::from_secs(1);
            self.cleanup(now).await;
        }
        self.receipts
            .poll(now, self.socket.as_ref(), &self.diagnostics, &self.emit)
            .await;
        if Instant::now() >= *next_refresh {
            *next_refresh = Instant::now() + REFRESH;
            if let Err(e) = self.announce(self.online(Presence::Entry)).await {
                (self.emit)(Event::Warning {
                    detail: e.to_string(),
                });
            }
        }
    }

    async fn cleanup(&mut self, now: Instant) {
        if let Some(n) = self.native.as_mut() {
            n.recent.expire(now);
            n.offers.expire(now)
        }
        self.seen
            .retain(|_, t| now.duration_since(*t) < Duration::from_secs(120));
        self.posts
            .retain(|_, t| now.duration_since(*t) < Duration::from_secs(120));
        self.check_native_presence(now).await;
        self.retry_rosters(now);
        let stale: Vec<_> = self
            .peers
            .iter()
            .filter_map(|(&addr, (peer, last))| {
                let expiry = if peer.discovery_only {
                    nwt_directory::TTL + Duration::from_secs(10)
                } else {
                    REFRESH * 3 + Duration::from_secs(10)
                };
                (now.duration_since(*last) > expiry).then_some(addr)
            })
            .collect();
        for addr in stale {
            self.legacy_departure(addr)
        }
    }

    // Complete the stop request only after the engine, including the
    // socket owning the port, has been dropped.
    async fn shutdown(mut self) -> Result<()> {
        // Drain pending receipts and file states before the next bind starts.
        self.interrupt_transfers().await;
        for addr in self.peers.keys().copied().collect::<Vec<_>>() {
            self.offline(addr);
        }
        self.terminate(|_| true, Stage::Cancelled);
        self.secure_jobs.shutdown().await;
        self.pool.jobs.shutdown().await;
        self.announce(Body::Exit).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(start_paused = true)]
    async fn udp_backoff_keeps_control_channel_responsive() {
        let socket = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        let deadline = Instant::now() + UDP_BACKOFF;
        let mut buf = [0u8; 16];
        let (tx, mut rx) = mpsc::channel(1);
        tx.send(Action::Stop).await.unwrap();
        tokio::select! {
            biased;
            _ = read_udp(Some(&socket), &mut buf, Some(deadline)) => panic!("backoff did not wait"),
            Some(Action::Stop) = rx.recv() => assert!(Instant::now() < deadline),
        }
    }
}
