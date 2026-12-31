//! MCP write requests execute under a desktop grant. History is bounded and local.
//! The MCP response never includes edits, message text, device addresses or credentials.
use super::{
    BAD_QUERY, Bridge, DENIED, Desktop, Grant, Live, Scope, Store, attachments, now, query,
};
use serde::Serialize;
use serde_json::{Value, json};
use std::{
    sync::Arc,
    time::{Duration, Instant},
};
#[cfg(all(test, any(windows, target_os = "macos")))]
use utalk_core::Handle;
use utalk_core::{Peer, Quote, secure::Policy};
use utalk_mcp_contract::{args::Arguments, tools::WAIT_SEND};
#[cfg(all(test, any(windows, target_os = "macos")))]
use utalk_storage::journal::Notice;

#[cfg(all(test, any(windows, target_os = "macos")))]
use super::{Rights, Root, identifier};
#[cfg(all(test, any(windows, target_os = "macos")))]
use std::collections::HashMap;
#[cfg(all(test, any(windows, target_os = "macos")))]
use utalk_storage::History;

mod action;
mod group;
mod lifecycle;
mod prepare;
mod progress;
mod proposal;
mod queued;
mod send;
mod sources;
mod stored;
mod submit;
mod views;
use attachments::Attachment;
use group::{Group, PERMISSION, ROOM_CHANGED};
use progress::Progress;
use proposal::validate;
pub(crate) use stored::Saved;

#[cfg(all(test, any(windows, target_os = "macos")))]
mod attachment_tests;
#[cfg(all(test, any(windows, target_os = "macos")))]
mod group_tests;
#[cfg(all(test, any(windows, target_os = "macos")))]
mod queued_tests;
#[cfg(all(test, any(windows, target_os = "macos")))]
mod tests;

const TTL: Duration = Duration::from_secs(15 * 60);
const POLL: Duration = Duration::from_millis(500);
const INVALID: &str = "发送记录不存在、已处理或已失效";
const RECIPIENT: &str = "仅支持已授权的在线 uTalk 安全单聊和内网通原生单聊，请核实接收人";
const PENDING: &str = "此会话还有待发消息，引用和附件请稍后再发";
const SOURCE: &str = "原消息已变化、不可引用或超出授权范围";
/// Tools served by the sending pipeline: writes, send records and the
/// group and attachment lookups that share its write-scope resolution.
/// The draft tools that can put a message on the network.
pub(super) const SUBMITS: [&str; 6] = [
    "create_action",
    "send_group_message",
    "send_attachment",
    "send_message",
    "send_reply",
    "retry_send",
];

pub(super) const TOOLS: [&str; 11] = [
    "create_action",
    "list_group_members",
    "send_group_message",
    "list_attachment_roots",
    "send_attachment",
    "send_message",
    "send_reply",
    "get_send_status",
    "wait_for_send",
    "list_sends",
    "retry_send",
];

#[derive(Serialize, PartialEq, Clone, Copy, Debug)]
#[serde(rename_all = "lowercase")]
enum Status {
    #[serde(rename = "sending")]
    Preparing,
    Queued,
    Sending,
    Sent,
    Delivered,
    Failed,
    Partial,
    Cancelled,
    Expired,
    Accepted,
}

#[derive(Clone)]
pub(super) struct Draft {
    id: String,
    owner: String,
    client: String,
    scope: Scope,
    peer: Peer,
    text: String,
    group: Option<Group>,
    attachment: Option<Attachment>,
    action: bool,
    due_at: Option<i64>,
    actions: Vec<Value>,
    progress: Progress,
    error: Option<String>,
    quote: Option<Quote>,
    request: Option<String>,
    digest: [u8; 32],
    created_at: i64,
    created: Instant,
    deferred: bool,
    status: Status,
    attempt: u64,
    tool: String,
}

impl Draft {
    fn expires(&self) -> i64 {
        self.created_at + self.lifetime().as_millis() as i64
    }
    fn lifetime(&self) -> Duration {
        if self.deferred { queued::TTL } else { TTL }
    }
    fn timed_out(&self) -> bool {
        self.created.elapsed() >= self.lifetime() || now() >= self.expires()
    }
    fn record(&mut self, action: &str) {
        self.actions.push(json!({"at":now(),"action":action}));
        if self.actions.len() > 32 {
            self.actions.remove(0);
        }
    }
    fn active(&self) -> bool {
        matches!(self.status, Status::Preparing | Status::Queued) || self.progress.active()
    }
    fn cancel(&mut self, reason: &str) {
        self.status = Status::Cancelled;
        self.record(reason);
    }
    fn matches_peer(&self, p: &Peer) -> bool {
        !p.changed
            && p.addr == self.peer.addr
            && p.fingerprint == self.peer.fingerprint
            && p.nwt_uid == self.peer.nwt_uid
            && p.native_chat == self.peer.native_chat
            && p.user == self.peer.user
            && p.host == self.peer.host
            && p.nick == self.peer.nick
    }
}

fn recipient<'a>(live: &'a Live, policy: &Policy, scope: &Scope) -> Result<&'a Peer, String> {
    let p = live.online.get(&scope.key).ok_or(RECIPIENT)?;
    let supported = if p.native_chat {
        p.nwt_uid.is_some() && p.fingerprint.is_none()
    } else {
        p.fingerprint.is_some()
    };
    if !supported
        || scope.key.starts_with("room:")
        || p.changed
        || policy.blocked(p)
        || policy.changed(p)
    {
        return Err(RECIPIENT.into());
    }
    Ok(p)
}

#[cfg(all(test, any(windows, target_os = "macos")))]
async fn stage(b: &Bridge, token: &str, tool: &str, args: Value) -> Result<Value, String> {
    let (client, version) = b.store.authenticate(token)?;
    let epoch = (b.store.access)().ok_or(DENIED)?.0;
    let request = query::Request {
        token: token.into(),
        tool: tool.into(),
        args,
    };
    if !client.allows(tool) {
        return Err(DENIED.into());
    }
    match b.store.prepare(&client, &request, epoch, version).await? {
        Work::Submit(id) => Ok(b.store.live.lock().unwrap().find_draft(&id)?.summary()),
        Work::Reply(v) => Ok(v),
        Work::Retry(_, _) => Err(INVALID.into()),
    }
}

enum Work {
    Reply(Value),
    Submit(String),
    Retry(String, Vec<String>),
}

// Cancelling a timed-out pipe request never starts another dispatch. If it
// reached the transport, treat its outcome as unknown and retain the ID.
struct InFlight<'a> {
    owner: &'a Store,
    id: &'a str,
    armed: bool,
}
impl Drop for InFlight<'_> {
    fn drop(&mut self) {
        if self.armed {
            self.owner.update(self.id, |d| {
                if d.status == Status::Preparing
                    || d.progress.busy
                    || (d.action && d.status == Status::Sending)
                {
                    d.progress.busy = false;
                    d.progress.interrupt();
                    d.progress.stale = true;
                    d.status = Status::Failed;
                    d.record("请求未完成，请先核实结果");
                }
            });
        }
    }
}

impl Store {
    pub(super) async fn send_command(
        self: &Arc<Self>,
        client: &Grant,
        req: &query::Request,
        epoch: u64,
        version: u64,
    ) -> Result<Value, String> {
        self.settle_sends().await;
        if req.tool == WAIT_SEND {
            return self.wait_for_send(client, req, epoch, version).await;
        }
        let work = match self.prepare(client, req, epoch, version).await {
            // Not held in memory: an earlier run may have kept it.
            Err(e) if e == INVALID && req.tool == "get_send_status" => {
                let id = req.args["send_id"].as_str().unwrap_or_default();
                if self.live.lock().unwrap().drafts.iter().any(|d| d.id == id) {
                    return Err(e);
                }
                return self.stored_send(client, id).await?.ok_or(e);
            }
            other => other?,
        };
        let (id, selection) = match work {
            Work::Reply(mut v) => {
                match req.tool.as_str() {
                    "get_send_status" => self.with_transfer(client, &mut v).await,
                    "list_sends" => {
                        self.with_stored_sends(client, &mut v, prepare::HISTORY_PER_CLIENT)
                            .await
                    }
                    _ => {}
                }
                return Ok(v);
            }
            Work::Submit(id) => (id, None),
            Work::Retry(id, ids) => (id, Some(ids)),
        };
        // Keep a new send before it can reach the network: a restart must
        // never forget a request_id it may already have sent.
        if selection.is_none()
            && let Err(e) = self.save_send(&id).await
        {
            if let Ok(d) = self.live.lock().unwrap().find_draft(&id) {
                d.cancel("无法保存发送记录");
            }
            self.draft_signal.notify_one();
            return Err(e);
        }
        let mut guard = InFlight {
            owner: self,
            id: &id,
            armed: selection.is_none(),
        };
        let result = if req.tool == "create_action" {
            self.accept_action(&id, epoch, version).await
        } else if selection.is_none() {
            self.submit_new(&id, epoch, version).await
        } else {
            self.submit(&id, selection, epoch, version).await
        };
        if let Err(e) = result {
            {
                let mut l = self.live.lock().unwrap();
                let d = l.find_draft(&id)?;
                if d.status == Status::Preparing {
                    d.status = Status::Failed;
                    d.record("未提交");
                }
            }
            guard.armed = false;
            let _ = self.save_send(&id).await;
            if matches!(
                e.as_str(),
                DENIED
                    | SOURCE
                    | ROOM_CHANGED
                    | INVALID
                    | RECIPIENT
                    | BAD_QUERY
                    | PERMISSION
                    | PENDING
            ) {
                return Err(e);
            }
            return Err("提交失败，请查询发送记录并核实接收方、原消息或附件".into());
        }
        guard.armed = false;
        let _ = self.save_send(&id).await;
        let mut summary = self.live.lock().unwrap().find_draft(&id)?.summary();
        self.with_transfer(client, &mut summary).await;
        Ok(summary)
    }

    /// Poll the status of one send until it settles or the wait ends. The
    /// draft signal belongs to the monitor; never consume it here.
    async fn wait_for_send(
        self: &Arc<Self>,
        client: &Grant,
        req: &query::Request,
        epoch: u64,
        version: u64,
    ) -> Result<Value, String> {
        let wait =
            utalk_mcp_contract::args::WaitForSend::parse(req.args.as_object().ok_or(BAD_QUERY)?)
                .ok_or(BAD_QUERY)?;
        let timeout = wait.timeout_ms.map_or(10_000, |t| t.0);
        let deadline = tokio::time::Instant::now() + Duration::from_millis(timeout);
        let status = query::Request {
            token: String::new(),
            tool: "get_send_status".into(),
            args: json!({ "send_id": wait.send_id.as_str() }),
        };
        loop {
            let mut data = Box::pin(self.send_command(client, &status, epoch, version)).await?;
            let settled = self.settled(wait.send_id.as_str(), &data);
            if settled || tokio::time::Instant::now() >= deadline {
                data["settled"] = json!(settled);
                return Ok(data);
            }
            tokio::time::sleep_until(deadline.min(tokio::time::Instant::now() + POLL)).await;
        }
    }

    /// Nothing more will happen to a send without a new request.
    fn settled(&self, id: &str, data: &Value) -> bool {
        if let Ok(d) = self.live.lock().unwrap().find_draft(id) {
            return !d.active();
        }
        // Kept from an earlier run: only a transfer can still move.
        !matches!(data["status"].as_str(), Some("queued" | "sending"))
            && !matches!(
                data["transfer"]["stage"].as_str(),
                Some("queued" | "waiting" | "transferring")
            )
    }

    /// The grant registry and effective desktop policy can change during any
    /// awaited read. Call under the Live lock before using a prepared request.
    fn draft_policy(&self, live: &Live, epoch: u64, version: u64) -> Result<Policy, String> {
        let (current, policy) = (self.access)().ok_or(DENIED)?;
        if current != epoch || live.version != version || !live.registry.enabled {
            return Err(DENIED.into());
        }
        Ok(policy)
    }

    fn update(&self, id: &str, change: impl FnOnce(&mut Draft)) {
        if let Ok(d) = self.live.lock().unwrap().find_draft(id) {
            change(d);
            self.draft_signal.notify_one();
        }
    }
}

impl Bridge {
    /// A desktop retry of failed group members, under the current lock epoch.
    pub async fn retry_send(&self, send_id: &str, members: Vec<String>) -> Result<(), String> {
        let epoch = (self.store.access)().ok_or(DENIED)?.0;
        let version = self.store.live.lock().unwrap().version;
        self.store
            .submit(send_id, Some(members), epoch, version)
            .await
    }

    /// Run rules, flush queued texts and prune expired records until the
    /// process exits. Report changes to the desktop, which must keep
    /// `desktop` alive for as long as it wants notifications.
    pub async fn monitor(&self, desktop: Arc<dyn Desktop>) {
        self.store.live.lock().unwrap().desktop = Some(desktop.clone());
        loop {
            let signal =
                tokio::time::timeout(Duration::from_secs(15), self.store.draft_signal.notified())
                    .await
                    .is_ok();
            self.store.run_rules().await;
            self.store.flush_offline().await;
            self.store.settle_sends().await;
            self.store.sync_sends().await;
            let (changed, actions) = {
                let mut l = self.store.live.lock().unwrap();
                (l.prune(), std::mem::take(&mut l.actions_changed))
            };
            if signal || changed {
                desktop.sends_changed();
            }
            if actions {
                desktop.reminders_changed();
            }
        }
    }
}
