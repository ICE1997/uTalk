//! Send records kept in SQLite, so a send_id stays queryable and a repeated
//! request_id is answered, never sent again, after uTalk restarts. Links and
//! status only: the text and file path stay in memory.
use super::{Draft, Status, views::SentFile};
use crate::{Grant, Store, now};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use utalk_storage::mcp_sends::SendRecord;

/// What a record last held: status and the attachment's links.
pub(crate) type Saved = (String, Option<String>, Option<i64>);

const HOUR: i64 = 3_600_000;

/// The request content, its conversation and the quoted message. The same
/// request_id with another digest is a different request.
pub(super) fn request_digest(content: &[u8; 32], key: &str, source: Option<i64>) -> [u8; 32] {
    Sha256::new()
        .chain_update(b"utalk/mcp/send/v1")
        .chain_update(content)
        .chain_update((key.len() as u64).to_le_bytes())
        .chain_update(key.as_bytes())
        .chain_update(source.map_or([0xff; 8], i64::to_le_bytes))
        .finalize()
        .into()
}

fn status_name(status: Status) -> String {
    serde_json::to_value(status)
        .ok()
        .and_then(|v| v.as_str().map(str::to_owned))
        .unwrap_or_default()
}

impl Draft {
    fn send_record(&self) -> SendRecord {
        let (transfer_uid, message_id) = match self.sent_file() {
            Some(SentFile::Transfer(uid)) => (Some(uid), None),
            Some(SentFile::Row(row)) => (None, Some(row)),
            None => (None, None),
        };
        SendRecord {
            send_id: self.id.clone(),
            owner: self.owner.clone(),
            request_id: self.request.clone(),
            digest: request_digest(&self.digest, &self.scope.key, self.source()),
            thread: self.scope.key.clone(),
            conversation: self.scope.id.clone(),
            kind: self.kind().into(),
            tool: self.tool.clone(),
            status: status_name(self.status),
            transfer_uid,
            message_id,
            created_at: self.created_at,
            expires_at: self.expires(),
        }
    }
}

fn saved(r: &SendRecord) -> Saved {
    (r.status.clone(), r.transfer_uid.clone(), r.message_id)
}

impl Store {
    /// Settle what the previous run left open, once per run.
    pub(super) async fn settle_sends(&self) {
        self.sends_settled
            .get_or_init(|| async {
                let owners: Vec<String> = {
                    let l = self.live.lock().unwrap();
                    l.registry.grants.iter().map(|g| g.id.clone()).collect()
                };
                let _ = self.db.settle_mcp_sends(&owners, now()).await;
            })
            .await;
    }

    /// Write one record now. A new send is kept before it is submitted.
    pub(super) async fn save_send(&self, id: &str) -> Result<(), String> {
        let record = {
            let mut l = self.live.lock().unwrap();
            l.find_draft(id)?.send_record()
        };
        self.db
            .save_mcp_send(&record, now())
            .await
            .map_err(|_| crate::STORAGE)?;
        let mut l = self.live.lock().unwrap();
        l.saved_sends.insert(record.send_id.clone(), saved(&record));
        Ok(())
    }

    /// Write the records whose status or links changed since last written.
    pub(super) async fn sync_sends(&self) {
        let (changed, prune) = {
            let mut l = self.live.lock().unwrap();
            let records: Vec<SendRecord> = l
                .drafts
                .iter()
                .filter(|d| d.status != Status::Preparing)
                .map(Draft::send_record)
                .filter(|r| l.saved_sends.get(&r.send_id) != Some(&saved(r)))
                .collect();
            let live: std::collections::HashSet<_> =
                l.drafts.iter().map(|d| d.id.clone()).collect();
            l.saved_sends.retain(|id, _| live.contains(id));
            let prune = now() - l.sends_pruned_at > HOUR;
            if prune {
                l.sends_pruned_at = now();
            }
            (records, prune)
        };
        if prune {
            let owners: Vec<String> = {
                let l = self.live.lock().unwrap();
                l.registry.grants.iter().map(|g| g.id.clone()).collect()
            };
            let _ = self.db.prune_mcp_sends(&owners, now()).await;
        }
        for record in changed {
            if self.db.save_mcp_send(&record, now()).await.is_ok() {
                let mut l = self.live.lock().unwrap();
                if l.drafts.iter().any(|d| d.id == record.send_id) {
                    l.saved_sends.insert(record.send_id.clone(), saved(&record));
                }
            }
        }
    }

    /// A kept record, if its conversation is still in the client's grant.
    fn visible(client: &Grant, record: &SendRecord) -> bool {
        record.owner == client.id
            && client
                .scope_for(&record.thread)
                .is_some_and(|s| s.id == record.conversation)
    }

    async fn stored_summary(&self, client: &Grant, r: &SendRecord) -> Value {
        let mut data = json!({
            "send_id": r.send_id, "conversation_id": r.conversation, "status": r.status,
            "kind": r.kind, "created_at": r.created_at, "expires_at": r.expires_at,
        });
        let file = match (&r.transfer_uid, r.message_id) {
            (Some(uid), _) => Some(SentFile::Transfer(uid.clone())),
            (None, Some(row)) => Some(SentFile::Row(row)),
            (None, None) => None,
        };
        if matches!(r.kind.as_str(), "file" | "image") {
            self.attach_transfer(client, &mut data, &r.conversation, &r.thread, file)
                .await;
        }
        data
    }

    /// The status of a send this run no longer holds in memory.
    pub(super) async fn stored_send(
        &self,
        client: &Grant,
        send_id: &str,
    ) -> Result<Option<Value>, String> {
        let record = self
            .db
            .mcp_send(&client.id, send_id, now())
            .await
            .map_err(|_| crate::STORAGE)?;
        match record.filter(|r| Self::visible(client, r)) {
            Some(r) => Ok(Some(self.stored_summary(client, &r).await)),
            None => Ok(None),
        }
    }

    /// The answer to a request_id that an earlier run already took.
    pub(super) async fn stored_request(
        &self,
        client: &Grant,
        request_id: &str,
        digest: [u8; 32],
    ) -> Result<Option<Value>, String> {
        let Some(r) = self
            .db
            .mcp_send_by_request(&client.id, request_id, now())
            .await
            .map_err(|_| crate::STORAGE)?
        else {
            return Ok(None);
        };
        if r.digest != digest || !Self::visible(client, &r) {
            return Err("request_id 已对应另一条请求".into());
        }
        Ok(Some(self.stored_summary(client, &r).await))
    }

    /// Kept records missing from memory, newest first, after the live ones.
    pub(super) async fn with_stored_sends(&self, client: &Grant, list: &mut Value, limit: usize) {
        let Some(items) = list["items"].as_array() else {
            return;
        };
        let shown: std::collections::HashSet<String> = items
            .iter()
            .filter_map(|i| i["send_id"].as_str().map(str::to_owned))
            .collect();
        let held: std::collections::HashSet<String> = {
            let l = self.live.lock().unwrap();
            l.drafts.iter().map(|d| d.id.clone()).collect()
        };
        let Ok(records) = self.db.mcp_sends(&client.id, limit as i64, now()).await else {
            return;
        };
        let mut extra = Vec::new();
        for r in records {
            if shown.len() + extra.len() >= limit {
                break;
            }
            // A record still held but hidden by policy stays hidden.
            if shown.contains(&r.send_id) || held.contains(&r.send_id) || !Self::visible(client, &r)
            {
                continue;
            }
            extra.push(json!({
                "send_id": r.send_id, "conversation_id": r.conversation, "status": r.status,
                "kind": r.kind, "created_at": r.created_at, "expires_at": r.expires_at,
            }));
        }
        if let Some(items) = list["items"].as_array_mut() {
            items.extend(extra);
        }
    }
}
