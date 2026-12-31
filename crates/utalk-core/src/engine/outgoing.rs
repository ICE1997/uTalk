//! Presence, text encoding and outbound packet dispatch.
use super::{ClassicRoute, Route};
use crate::{Addr, Engine, Error, Event, Quote, Result, Signal, net_errors::transient};
use std::{io, sync::atomic::Ordering};
use tokio::net::UdpSocket;
use utalk_protocol::{Body, Charset, Presence};

impl Engine {
    pub(crate) fn online(&self, kind: Presence) -> Body {
        Body::Online {
            kind,
            nick: self.cfg.nick.clone(),
            group: if self.cfg.department.is_empty() {
                "uTalk".into()
            } else {
                self.cfg.department.clone()
            },
        }
    }
    pub(crate) fn packet(&mut self, body: &Body, charset: Charset) -> Result<(u64, Vec<u8>)> {
        let id = self.messaging.next_packet_id();
        let bytes = self.codec.encode(id, body, charset)?;
        // While 内网通 discovery runs, mark presence so 内网通 lists only the
        // native contact, never a second, 飞鸽 one. Other packets go only to
        // a peer uTalk talks IPMsg with, a 内网通 whose native chat is down
        // included: those stay plain, or 内网通 would drop them.
        if self.discovery.native.is_some() && matches!(body, Body::Online { .. } | Body::Exit) {
            return Ok((id, utalk_protocol::ipmsg::shiyeline(bytes)?));
        }
        Ok((id, bytes))
    }
    pub(crate) fn ipmsg(&self) -> Result<&UdpSocket> {
        self.socket.as_deref().ok_or(Error::Inactive)
    }
    pub(crate) async fn announce(&mut self, body: Body) -> Result<()> {
        if matches!(
            body,
            Body::Online {
                kind: Presence::Entry,
                ..
            }
        ) && !self.security.policy.require_secure
            && let Some(native) = &mut self.discovery.native
            && let Err(e) = native.announce(&self.cfg.targets).await
        {
            self.diagnostics.record(Signal::AnnouncementFailed);
            (self.emit)(Event::Warning {
                detail: format!("内网通发现发送失败。{e}"),
            });
        }
        if self.socket.is_none() {
            return Ok(());
        }
        let (_, bytes) = self.packet(&body, Charset::Gbk)?;
        // An unreachable address (macOS EHOSTDOWN after an ARP miss) is "not
        // delivered this time", never a socket fault or a periodic warning.
        let mut failed = Vec::new();
        for addr in &self.cfg.targets {
            if let Err(error) = self.ipmsg()?.send_to(&bytes, addr).await
                && !transient(&error)
            {
                failed.push((*addr, error));
            }
        }
        if let Some((addr, error)) = failed.first() {
            let detail = format!(
                "{} 个发现地址发送失败，首个为 {addr}。{error}",
                failed.len()
            );
            if failed.len() == self.cfg.targets.len() {
                self.faulty.store(true, Ordering::Relaxed);
                return Err(io::Error::new(error.kind(), detail).into());
            }
            (self.emit)(Event::Warning { detail });
        }
        Ok(())
    }

    pub(super) async fn send(
        &mut self,
        to: Addr,
        text: String,
        expected: Option<(String, String)>,
        quote: Option<Quote>,
        batch_item: Option<String>,
    ) -> Result<u64> {
        let peer = &self.peers.get(&to).ok_or(Error::Offline)?.0;
        let route = Route::of(peer);
        if expected.is_none()
            && let Some(Ok(uid)) = route.classic().and_then(ClassicRoute::chat_uid)
        {
            return self.send_native(to, uid, text, quote, batch_item, None);
        }
        if expected.is_some_and(|(user, host)| peer.user != user || peer.host != host) {
            return Err(Error::Offline);
        }
        let charset = peer.charset;
        // Only 内网通 draws built-in faces. Others read their names.
        let wire = utalk_domain::faces::plain(&text).into_owned();
        if let Some(quote) = quote {
            if text.trim().is_empty() {
                return Err(utalk_protocol::Error::Invalid.into());
            }
            let msg = if peer.replies && charset == Charset::Utf8 {
                Body::Reply {
                    content: wire,
                    quote: quote.clone(),
                    receipt: true,
                }
            } else {
                Body::Text {
                    content: quote.plain(&wire),
                    receipt: true,
                }
            };
            let id = self.send_packet(to, &msg, charset).await?;
            (self.emit)(Event::Reply {
                document: None,
                addr: to,
                id,
                text,
                quote,
                outgoing: true,
            });
            return Ok(id);
        }
        let msg = Body::Text {
            content: wire,
            receipt: true,
        };
        let id = self.send_packet(to, &msg, charset).await?;
        (self.emit)(Event::Outgoing {
            batch_item,
            document: None,
            addr: to,
            id,
            text,
        });
        Ok(id)
    }
    pub(crate) async fn send_packet(
        &mut self,
        to: Addr,
        msg: &Body,
        charset: Charset,
    ) -> Result<u64> {
        if self.messaging.receipts.full() {
            return Err(Error::Full);
        }
        let (id, bytes) = self.packet(msg, charset)?;
        self.dispatch(to, id, bytes).await?;
        Ok(id)
    }
    pub(crate) async fn dispatch(&mut self, to: Addr, id: u64, bytes: Vec<u8>) -> Result<()> {
        let task = self.transmit(to, Some(id), &bytes).await?;
        self.messaging.receipts.sent(to, id, task, bytes);
        Ok(())
    }
}
