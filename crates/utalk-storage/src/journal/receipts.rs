use super::{Journal, Notice};
use crate::{Result, rooms::MemberStatus};
use std::net::SocketAddrV4;

pub(super) type Route = (SocketAddrV4, u64);

/// All local text segments sharing a single wire acknowledgement.
pub(super) struct PendingText {
    key: String,
    batch_item: Option<String>,
    pub(super) rows: Vec<i64>,
}

impl PendingText {
    pub(super) fn new(key: &str, id: i64, batch_item: Option<String>) -> Self {
        Self {
            key: key.to_owned(),
            batch_item,
            rows: vec![id],
        }
    }
}

/// An individual member of a group text or file delivery.
#[derive(Clone)]
pub(super) struct Recipient {
    pub(super) key: String,
    pub(super) row: i64,
    pub(super) index: usize,
}

impl Recipient {
    pub(super) fn new(key: &str, row: i64, index: usize) -> Self {
        Self {
            key: key.to_owned(),
            row,
            index,
        }
    }
}

impl Journal {
    pub(super) async fn receipt(
        &mut self,
        route: Route,
        delivered: bool,
    ) -> Result<Option<Notice>> {
        if let Some(Recipient { key, row, index }) = self.receipts.remove(&route) {
            let status = if delivered {
                MemberStatus::Delivered
            } else {
                MemberStatus::Failed
            };
            let message = self.db.delivered_to(&key, row, index, status, None).await?;
            return Ok(Some(Notice::Revised { key, message }));
        }
        let Some(PendingText {
            key,
            rows,
            batch_item,
        }) = self.pending.remove(&route)
        else {
            return Ok(None);
        };
        for &row in &rows {
            self.db.finish(row, delivered).await?;
        }
        if let [id] = rows.as_slice() {
            return Ok(Some(Notice::Receipt {
                key,
                id: *id,
                batch_item,
                delivered,
            }));
        }
        let mut messages = Vec::with_capacity(rows.len());
        for id in rows {
            messages.push(self.db.get_message(&key, id).await?);
        }
        Ok(Some(Notice::Revisions { key, messages }))
    }

    pub async fn finish(self) -> Result<()> {
        for Recipient { key, row, index } in self
            .receipts
            .into_values()
            .chain(self.uploads.into_values())
        {
            self.db
                .delivered_to(&key, row, index, MemberStatus::Failed, None)
                .await?;
        }
        for text in self.pending.into_values() {
            for id in text.rows {
                self.db.finish(id, false).await?
            }
        }
        Ok(())
    }
}
