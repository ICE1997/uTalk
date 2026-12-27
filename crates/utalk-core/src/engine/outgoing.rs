//! Presence, text encoding and outbound packet dispatch.
use super::*;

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
    pub(crate) fn next_packet_id(&mut self) -> u64 {
        self.seq = (self.seq % 0x7fff_ffff) + 1;
        u64::from(self.seq)
    }
    pub(crate) fn packet(&mut self, body: &Body, charset: Charset) -> Result<(u64, Vec<u8>)> {
        let id = self.next_packet_id();
        Ok((id, self.codec.encode(id, body, charset)?))
    }
    pub(crate) fn ipmsg(&self) -> Result<&UdpSocket> {
        self.socket.as_ref().ok_or(Error::Inactive)
    }
    pub(crate) async fn announce(&mut self, body: Body) -> Result<()> {
        if matches!(
            body,
            Body::Online {
                kind: Presence::Entry,
                ..
            }
        ) && !self.policy.require_secure
            && let Some(native) = &mut self.native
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
        let mut failed = Vec::new();
        for addr in &self.cfg.targets {
            if let Err(error) = self.ipmsg()?.send_to(&bytes, addr).await {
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
    ) -> Result<u64> {
        let peer = &self.peers.get(&to).ok_or(Error::Offline)?.0;
        if expected.is_none()
            && peer.native_chat
            && let Some(uid) = peer.nwt_uid.clone()
        {
            return self.send_native(to, &uid, text, quote);
        }
        if expected.is_some_and(|(user, host)| peer.user != user || peer.host != host) {
            return Err(Error::Offline);
        }
        let charset = peer.charset;
        if let Some(quote) = quote {
            if text.trim().is_empty() {
                return Err(utalk_protocol::Error::Invalid.into());
            }
            let msg = if peer.replies && charset == Charset::Utf8 {
                Body::Reply {
                    content: text.clone(),
                    quote: quote.clone(),
                    receipt: true,
                }
            } else {
                Body::Text {
                    content: quote.plain(&text),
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
            content: text.clone(),
            receipt: true,
        };
        let id = self.send_packet(to, &msg, charset).await?;
        (self.emit)(Event::Outgoing {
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
        if self.receipts.full() {
            return Err(Error::Full);
        }
        let (id, bytes) = self.packet(msg, charset)?;
        self.dispatch(to, id, bytes).await?;
        Ok(id)
    }
    pub(crate) async fn dispatch(&mut self, to: Addr, id: u64, bytes: Vec<u8>) -> Result<()> {
        let task = self.transmit(to, Some(id), &bytes).await?;
        self.receipts.sent(to, id, task, bytes);
        Ok(())
    }
}
