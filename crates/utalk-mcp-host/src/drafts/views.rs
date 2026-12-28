//! MCP only receives status and public handles. Personal content, paths and
//! addresses are desktop-only and pass a fresh access check before display.
use super::Draft;
use crate::{Bridge, DENIED};
use serde_json::{Value, json};

impl Draft {
    pub(super) fn summary(&self) -> Value {
        self.describe(true)
    }
    pub(super) fn describe(&self, details: bool) -> Value {
        let mut data = json!({
            "send_id": self.id, "conversation_id": self.scope.id, "status": self.status,
            "created_at": self.created_at, "expires_at": self.expires()
        });
        if self.action {
            data["kind"] = json!("action");
        }
        if let Some(id) = self.source() {
            data["reference"] = json!(format!("utalk:{}:{id}", self.scope.id));
        }
        if details && !self.progress.stale && self.group.as_ref().is_some_and(|g| g.visible) {
            data["deliveries"] = json!(self.progress.visible(false));
        }
        data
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
