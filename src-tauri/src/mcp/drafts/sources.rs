//! A quoted message must still exist with the same content when submitted.
//! Changes serialize with that final read and invalidate in-flight preparation.
use super::{Draft, SOURCE, validate};
use crate::mcp::{Bridge, DAY, Store, now};
use utalk_core::Quote;

impl Draft {
    pub(super) fn source(&self) -> Option<i64> {
        self.quote.as_ref().and_then(|q| q.local)
    }
}

impl Store {
    pub(super) async fn draft_quote(
        &self,
        key: &str,
        source: Option<i64>,
        days: u32,
    ) -> Result<Option<Quote>, String> {
        let Some(id) = source else { return Ok(None) };
        let m = self.db.get_message(key, id).await.map_err(|_| SOURCE)?;
        let at = now();
        if m.recalled
            || m.transfer.is_some()
            || m.at < at - i64::from(days) * DAY
            || m.at > at
            || m.text.trim().is_empty()
        {
            return Err(SOURCE.into());
        }
        let quote = Quote {
            packet: m.packet.parse().map_err(|_| SOURCE)?,
            mine: m.status.is_some(),
            excerpt: Quote::excerpt(&m.text),
            local: Some(id),
        };
        validate(&quote.excerpt).map_err(|_| SOURCE)?;
        Ok(Some(quote))
    }
}

impl Bridge {
    // Serialize local deletion with the final check and submission of a reply.
    // A failed delete leaves the original request intact.
    pub(crate) async fn change_messages(
        &self,
        key: &str,
        change: utalk_storage::Change,
    ) -> Result<(), String> {
        use utalk_storage::Change;
        let (through, ids) = match &change {
            Change::Clear { through } => (*through, vec![]),
            Change::Delete { ids } => (0, ids.clone()),
            _ => {
                return self
                    .store
                    .db
                    .change(key, change)
                    .await
                    .map_err(|e| e.to_string());
            }
        };
        let _guard = self.store.changes.lock().await;
        self.store
            .db
            .change(key, change)
            .await
            .map_err(|e| e.to_string())?;
        self.discard_sources(|scope, id| scope == key && (id <= through || ids.contains(&id)));
        Ok(())
    }

    pub(crate) fn discard_sources(&self, removed: impl Fn(&str, i64) -> bool) {
        let mut l = self.store.live.lock().unwrap();
        l.version = l.version.wrapping_add(1);
        let count = l.drafts.len();
        l.drafts
            .retain(|d| !d.source().is_some_and(|id| removed(&d.scope.key, id)));
        if l.drafts.len() != count {
            self.store.draft_signal.notify_one();
        }
    }
}
