//! Reverse connections between uTalk peers that announce `reverse/1`.
//!
//! A uTalk receiver pulls: it connects to the sender's port and sends
//! GetFile on a secure channel, for files and folders alike. When that
//! connect is refused, or has not finished within [`reverse::HEDGE`], the
//! receiver takes a ticket and sends `Body::Reverse` by UDP, as 内网通 does
//! with 1019. The sender checks that it still waits to send that packet
//! and file to that address, dials the receiver's port and opens a secure
//! channel that must present the receiver's key. Its first message repeats
//! the request. The receiver hands that channel to the ticket and sends its
//! GetFile on it; the sender then serves it through the usual checks.
//!
//! The UDP request is not authenticated. It can only make us dial the
//! address and key we already hold for a receiver we are waiting on, at
//! most [`reverse`]'s dial limit at a time.
use super::reverse::{self, Fallback, Key};
use crate::{
    Addr, Body, Engine, MAX_PACKET, Result, Signal,
    secure::{self, Channel, Identity, Job, Link},
};
use std::{io, net::Ipv4Addr};
use tokio::{net::TcpStream, time::timeout};
use utalk_protocol::Charset;

/// How long the sender waits for the receiver's GetFile on its dial-back.
const ASK: std::time::Duration = std::time::Duration::from_secs(10);

/// The connection a pull ends up with.
pub(crate) enum Dialed {
    /// Our own connect, before the secure handshake.
    Direct(TcpStream),
    /// The sender's dial-back, already authenticated.
    Back(Box<Channel>),
}

/// How to pull from a uTalk sender over the secure channel.
pub(crate) struct Pull {
    pub identity: Identity,
    /// The sender's key, which the channel must present.
    pub key: String,
    /// Set when the sender dials back (`reverse/1`).
    pub fallback: Option<Fallback<Dialed>>,
}

/// Connect to a uTalk sender and send `request`, or take its dial-back.
/// Only connect errors ask for one: a key mismatch fails as before.
pub(crate) async fn pull(
    bind: Ipv4Addr,
    addr: Addr,
    request: &[u8],
    pull: Pull,
) -> io::Result<Box<Channel>> {
    let direct = async { secure::connect(bind, addr).await.map(Dialed::Direct) };
    let dialed = match pull.fallback {
        Some(fallback) => reverse::race(direct, fallback).await?,
        None => direct.await?,
    };
    match dialed {
        Dialed::Direct(stream) => {
            Channel::request(stream, &pull.identity, &pull.key, request).await
        }
        Dialed::Back(mut channel) => {
            channel.send(request).await?;
            Ok(channel)
        }
    }
}

impl Engine {
    /// The secure route for pulling `packet`/`file` from `addr`, or None
    /// when the peer is not a secure uTalk one.
    pub(crate) fn secure_pull(
        &mut self,
        addr: Addr,
        packet: u64,
        file: u32,
    ) -> Result<Option<Pull>> {
        let Some((identity, key)) = self.route(addr)? else {
            return Ok(None);
        };
        Ok(Some(Pull {
            identity,
            key,
            fallback: self.secure_fallback(addr, packet, file),
        }))
    }

    /// What a pull needs to ask for a dial-back, if the sender announced
    /// `reverse/1`. The route itself is checked by [`Self::secure_pull`].
    fn secure_fallback(&mut self, addr: Addr, packet: u64, file: u32) -> Option<Fallback<Dialed>> {
        if !self.peers.get(&addr)?.0.reverse {
            return None;
        }
        let socket = self.socket.clone()?;
        let codec = self.codec.clone();
        let id = self.messaging.next_packet_id();
        Some(Fallback {
            reverse: self.security.reverse.clone(),
            ip: *addr.ip(),
            folder: None,
            ask: Box::new(move |key| {
                let Key::File(ticket) = key else {
                    return false;
                };
                let body = Body::Reverse {
                    packet,
                    file,
                    ticket: *ticket,
                };
                codec
                    .encode(id, &body, Charset::Utf8)
                    .is_ok_and(|bytes| socket.try_send_to(&bytes, addr.into()).is_ok())
            }),
            diagnostics: self.diagnostics.clone(),
        })
    }

    /// A receiver asked us to dial back for `packet`/`file`. Dial only the
    /// peer we hold at that address, only while we wait for its pull.
    pub(crate) fn dial_back(
        &mut self,
        addr: Addr,
        user: &str,
        host: &str,
        packet: u64,
        file: u32,
        ticket: u64,
    ) {
        if !self
            .peers
            .get(&addr)
            .is_some_and(|(p, _)| p.reverse && !p.changed && p.user == user && p.host == host)
        {
            return;
        }
        let Ok(Some((identity, key))) = self.route(addr) else {
            return;
        };
        if !self
            .pool
            .active
            .values()
            .any(|a| a.item.addr == addr && a.matches_pull(*addr.ip(), packet, file, 0))
        {
            return;
        }
        let body = Body::Reverse {
            packet,
            file,
            ticket,
        };
        let Ok((_, hello)) = self.packet(&body, Charset::Utf8) else {
            return;
        };
        let Some(slot) = self.security.reverse.dial() else {
            self.diagnostics.record(Signal::ReverseFailed);
            return;
        };
        let bind = *self.cfg.bind.ip();
        let diagnostics = self.diagnostics.clone();
        let codec = self.codec.clone();
        self.security.jobs.spawn(async move {
            let _slot = slot;
            let opened = async {
                let stream = timeout(reverse::DIAL, secure::connect(bind, addr)).await??;
                let mut channel = timeout(
                    reverse::DIAL,
                    Channel::request(stream, &identity, &key, &hello),
                )
                .await??;
                let request = timeout(ASK, channel.read(MAX_PACKET)).await??;
                // We dialed to serve a pull, not to take messages.
                match codec.decode(&request).map(|p| p.body) {
                    Ok(Body::GetFile { .. }) => Ok((Link::Secure(channel), request)),
                    _ => Err(io::Error::other("反向连接收到的不是下载请求")),
                }
            }
            .await;
            diagnostics.record(if opened.is_ok() {
                Signal::ReverseDialed
            } else {
                Signal::ReverseFailed
            });
            // The request goes through the same checks as an inbound one.
            Job::Received(opened)
        });
    }

    /// A sender dialed back with `ticket`. It must be the device we hold at
    /// that IP, and the ticket must have been issued for that IP.
    pub(crate) fn dialed_back(
        &mut self,
        channel: Box<Channel>,
        user: &str,
        host: &str,
        ticket: u64,
    ) {
        let Some(ip) = self
            .channel_peer(&channel, user, host)
            .filter(|p| p.reverse)
            .map(|p| *p.addr.ip())
        else {
            return;
        };
        self.security
            .reverse
            .deliver(&Key::File(ticket), ip, Dialed::Back(channel));
    }
}

#[cfg(test)]
#[path = "secure_reverse_tests.rs"]
mod tests;
