use super::{Journal, Notice, PendingText};
use crate::{Error, Extra, Result};
use std::net::SocketAddrV4;
use utalk_domain::{DocumentId, Quote};

pub(super) enum Direction {
    Incoming(u16),
    /// An offline message at its original time (Unix ms).
    Replayed(u16, i64),
    Outgoing(Option<String>),
}

impl Journal {
    pub(super) async fn direct(
        &mut self,
        addr: SocketAddrV4,
        packet: u64,
        text: String,
        document: Option<String>,
        direction: Direction,
        quote: Option<Quote>,
    ) -> Result<Option<Notice>> {
        if self.echo.is_some_and(|a| a != addr) {
            return Ok(None);
        }
        let (key, peer) = self.live.get(&addr).ok_or(Error::NoPeer)?;
        let (outgoing, segment, batch_item, at) = match direction {
            Direction::Outgoing(batch_item) => (true, 0, batch_item, None),
            Direction::Incoming(segment) => (false, segment, None, None),
            Direction::Replayed(segment, at) => (false, segment, None, Some(at)),
        };

        // Wire packets can repeat. The durable segment ID is the replay key,
        // whereas outgoing delivery acknowledgements still use the packet.
        let extra = if peer.native_chat
            && let (Some(uid), Some(doc)) = (&peer.nwt_uid, document)
        {
            let scope = DocumentId::from_parts(uid, &doc)
                .ok_or(Error::InvalidDirectoryEntry)?
                .segment(segment);
            if !outgoing && self.db.has_received_segment(key, &scope).await? {
                return Ok(None);
            }
            Some(Extra::Classic(scope, quote))
        } else {
            quote.map(Extra::Quote)
        };

        let message = self
            .db
            .append_at(key, peer, packet, text, outgoing, extra, at)
            .await?;
        if outgoing {
            self.pending
                .entry((addr, packet))
                .and_modify(|pending| pending.rows.push(message.id))
                .or_insert_with(|| PendingText::new(key, message.id, batch_item));
        }
        Ok(Some(Notice::Message {
            key: key.clone(),
            message,
        }))
    }

    pub(super) fn direct_author(
        &self,
        addr: SocketAddrV4,
        author: String,
        outgoing: bool,
    ) -> Option<(String, String)> {
        let (key, peer) = self.live.get(&addr)?;
        let device = if let Some(uid) = author.strip_prefix("nwt:") {
            if !peer.native_chat
                || peer.changed
                || peer.nwt_uid.as_deref() != Some(uid)
                || peer.fingerprint.is_some()
            {
                return None;
            }
            author
        } else {
            let node = peer.node.as_ref()?;
            if !outgoing && author != *node {
                return None;
            }
            node.clone()
        };
        Some((key.clone(), device))
    }
}
