//! MCP only receives status and public handles. Personal content, paths and
//! addresses are desktop-only and pass a fresh access check before display.
use super::Draft;
use crate::{Bridge, DENIED, Grant, Store, query::Request};
use serde_json::{Value, json};

/// Where the message of a sent attachment can be found.
pub(super) enum SentFile {
    Transfer(String),
    Row(i64),
}

/// Fields of `get_transfer_status` that describe the transfer itself.
const TRANSFER_FIELDS: [&str; 12] = [
    "reference",
    "message_id",
    "status",
    "stage",
    "size",
    "done",
    "paused",
    "interrupted",
    "bps",
    "recipients",
    "download_confirmed",
    "image_acknowledged",
];

impl Draft {
    pub(super) fn summary(&self) -> Value {
        self.describe(true)
    }
    pub(super) fn describe(&self, details: bool) -> Value {
        let mut data = json!({
            "send_id": self.id, "conversation_id": self.scope.id, "status": self.status,
            "created_at": self.created_at, "expires_at": self.expires()
        });
        data["kind"] = json!(self.kind());
        if let Some(id) = self.source() {
            data["reference"] = json!(format!("utalk:{}:{id}", self.scope.id));
        }
        if details && !self.progress.stale && self.group.as_ref().is_some_and(|g| g.visible) {
            data["deliveries"] = json!(self.progress.visible(false));
        }
        data
    }

    pub(super) fn kind(&self) -> &str {
        match &self.attachment {
            _ if self.action => "action",
            Some(a) => a.kind.as_str(),
            None => "text",
        }
    }

    pub(super) fn sent_file(&self) -> Option<SentFile> {
        if self.action || self.attachment.is_none() {
            return None;
        }
        match &self.group {
            None => self
                .progress
                .direct_file()
                .map(|uid| SentFile::Transfer(uid.to_owned())),
            Some(_) => self.progress.file_row.map(SentFile::Row),
        }
    }

    fn desktop(&self) -> Value {
        let (protocol, address) = match &self.group {
            Some(g) => (
                if g.seat.native.is_some() {
                    "内网通原生群"
                } else {
                    "uTalk 群聊"
                },
                String::new(),
            ),
            None => (
                if self.peer.native_chat {
                    "内网通原生"
                } else {
                    "uTalk 安全连接"
                },
                self.peer.addr.to_string(),
            ),
        };
        let mut data = json!({
            "id": self.id, "send_id": self.id, "client": self.client, "key": self.scope.key, "name": self.peer.nick,
            "address": address, "protocol": protocol, "actions": self.actions, "error":self.error,
            "text": self.text, "quote": self.quote.as_ref().map(|q| &q.excerpt), "source": self.source(),
            "created_at": self.created_at, "expires_at": self.expires(), "status": self.status,
            "group":self.group.is_some(), "attachment":self.attachment.as_ref().map(|f|json!({
                "name":f.name,"size":f.size,"kind":f.kind,"path":f.path()
            }))
        });
        if self.action {
            data["kind"] = json!("action");
            data["due_at"] = json!(self.due_at);
            data["protocol"] = json!("本机待办");
            data["address"] = json!("");
        }
        if let Some(group) = &self.group {
            data["member_count"] = json!(group.recipients.len());
            data["mentions"] = json!(group.mentions());
            data["deliveries"] = json!(self.progress.visible(true));
        }
        data
    }
}

impl Store {
    /// Add the attachment's message reference and its current transfer to a
    /// send record, through the same checks as `get_transfer_status`.
    pub(super) async fn with_transfer(&self, client: &Grant, data: &mut Value) {
        if !client.allows("get_transfer_status") {
            return;
        }
        let Some(id) = data["send_id"].as_str() else {
            return;
        };
        let found = {
            let mut l = self.live.lock().unwrap();
            l.find_draft(id)
                .ok()
                .filter(|d| d.attachment.is_some() && !d.action)
                .map(|d| (d.scope.id.clone(), d.scope.key.clone(), d.sent_file()))
        };
        let Some((conversation, key, file)) = found else {
            return;
        };
        self.attach_transfer(client, data, &conversation, &key, file)
            .await;
    }

    pub(super) async fn attach_transfer(
        &self,
        client: &Grant,
        data: &mut Value,
        conversation: &str,
        key: &str,
        file: Option<SentFile>,
    ) {
        if !client.allows("get_transfer_status") {
            return;
        }
        // Known once the transport has recorded the message.
        data["message_reference"] = Value::Null;
        let Some(file) = file else {
            return;
        };
        let row = match file {
            SentFile::Row(row) => Some(row),
            SentFile::Transfer(uid) => self
                .db
                .outgoing_transfer_message(key, &uid)
                .await
                .ok()
                .flatten(),
        };
        let Some(row) = row else {
            return;
        };
        let reference = format!("utalk:{conversation}:{row}");
        let request = Request {
            token: String::new(),
            tool: "get_transfer_status".into(),
            args: json!({ "reference": reference }),
        };
        let Ok(found) = self.query(&mut client.clone(), &request).await else {
            return;
        };
        let Some(item) = found["items"].as_array().and_then(|i| i.first()) else {
            return;
        };
        let mut transfer = serde_json::Map::new();
        for field in TRANSFER_FIELDS {
            if let Some(v) = item.get(field) {
                transfer.insert(field.into(), v.clone());
            }
        }
        if let (Some(size), Some(done)) = (item["size"].as_u64(), item["done"].as_u64()) {
            let progress = (done.min(size) * 100)
                .checked_div(size)
                .or_else(|| (item["status"] == "completed").then_some(100));
            transfer.insert("progress".into(), json!(progress));
        }
        data["message_id"] = json!(row.to_string());
        data["message_reference"] = json!(reference);
        data["transfer"] = Value::Object(transfer);
    }
}

impl Bridge {
    /// Send records for the settings page, without message text.
    pub fn desktop_drafts(&self) -> Result<Vec<Value>, String> {
        let mut l = self.store.live.lock().unwrap();
        let (_, policy) = (self.store.access)().ok_or(DENIED)?;
        l.prune();
        l.drafts
            .retain(|d| !policy.changed(&d.peer) && !policy.blocked(&d.peer));
        Ok(l.drafts.iter().map(Draft::desktop).collect())
    }
}
