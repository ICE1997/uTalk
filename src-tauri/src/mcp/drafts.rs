//! MCP write requests execute under a desktop grant. History is bounded and local.
//! The MCP response never includes edits, message text, device addresses or credentials.
use super::*;
use std::time::{Duration, Instant};
use tauri::{Emitter, Manager};
use utalk_core::{Handle, Quote};
mod action;
mod group;
mod progress;
mod queued;
mod send;
use attachments::Attachment;
use group::{Group, PERMISSION, ROOM_CHANGED};
use progress::Progress;

#[cfg(all(test, windows))]
mod attachment_tests;
#[cfg(all(test, windows))]
mod group_tests;
#[cfg(all(test, windows))]
mod queued_tests;
#[cfg(all(test, windows))]
mod tests;

const TTL: Duration = Duration::from_secs(15 * 60);
const INVALID: &str = "发送记录不存在、已处理或已失效";
const RECIPIENT: &str = "仅支持已授权的在线 uTalk 安全单聊和内网通原生单聊，请核实接收人";
const SOURCE: &str = "原消息已变化、不可引用或超出授权范围";
pub(super) const TOOLS: [&str; 10] = [
    "create_action",
    "list_group_members",
    "send_group_message",
    "list_attachment_roots",
    "send_attachment",
    "send_message",
    "send_reply",
    "get_send_status",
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
    fn source(&self) -> Option<i64> {
        self.quote.as_ref().and_then(|q| q.local)
    }
    fn summary(&self) -> Value {
        self.describe(true)
    }
    fn describe(&self, details: bool) -> Value {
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
    fn record(&mut self, action: &str) {
        self.actions.push(json!({"at":now(),"action":action}));
        if self.actions.len() > 32 {
            self.actions.remove(0);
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

fn validate(text: &str) -> Result<(), String> {
    let invalid = |c: char| {
        c.is_control() && !matches!(c, '\r' | '\n' | '\t')
            || matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' | '\u{fffe}' | '\u{ffff}')
    };
    if text.trim().is_empty() || text.chars().count() > 2000 || text.chars().any(invalid) {
        return Err("请使用 1–2000 字纯文本，不可包含无效控制字符".into());
    }
    Ok(())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Proposal {
    conversation_id: Option<String>,
    reference: Option<String>,
    #[serde(default)]
    text: String,
    request_id: Option<String>,
    #[serde(default)]
    mentions: Vec<String>,
    root_id: Option<String>,
    path: Option<String>,
    kind: Option<String>,
    due_at: Option<i64>,
}

impl Proposal {
    fn parse(client: &Grant, req: &query::Request) -> Result<(Self, Scope, Option<i64>), String> {
        let p: Self = serde_json::from_value(req.args.clone()).map_err(|_| BAD_QUERY)?;
        let action = req.tool == "create_action";
        if action {
            if req.args.get("mentions").is_some() || !client.allows("create_action") {
                return Err(PERMISSION.into());
            }
            action::validate_action(&p.text, p.due_at)?;
        } else if req.args.get("due_at").is_some() {
            return Err(BAD_QUERY.into());
        }
        let attachment = req.tool == "send_attachment";
        if !attachment || !p.text.is_empty() {
            validate(&p.text)?;
        }
        if let Some(key) = &p.request_id
            && (key.is_empty()
                || key.len() > 64
                || !key
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_')))
        {
            return Err(BAD_QUERY.into());
        }
        if attachment {
            if !client.rights.can_attach
                || req.args.get("root_id").is_some_and(Value::is_null)
                || p.path.is_none()
                || !matches!(p.kind.as_deref(), Some("file" | "image"))
                || req.args.get("mentions").is_some()
            {
                return Err(PERMISSION.into());
            }
        } else if p.root_id.is_some() || p.path.is_some() || p.kind.is_some() {
            return Err(BAD_QUERY.into());
        }
        let (id, source) = match (&*req.tool, &p.conversation_id, &p.reference) {
            ("send_message" | "send_group_message" | "send_attachment", Some(id), None) => {
                (id.as_str(), None)
            }
            ("send_reply" | "create_action", None, Some(r)) => {
                let (id, n) = r
                    .strip_prefix("utalk:")
                    .and_then(|s| s.split_once(':'))
                    .ok_or(BAD_QUERY)?;
                let n = n
                    .parse::<i64>()
                    .ok()
                    .filter(|i| *i > 0 && i.to_string() == n)
                    .ok_or(BAD_QUERY)?;
                (id, Some(n))
            }
            _ => return Err(BAD_QUERY.into()),
        };
        let scope = client
            .scopes
            .iter()
            .find(|s| s.id == id)
            .ok_or(BAD_QUERY)?
            .clone();
        if action {
            return Ok((p, scope, source));
        }
        if scope.key.starts_with("room:") {
            if !client.rights.can_group || req.tool == "send_message" {
                return Err(PERMISSION.into());
            }
        } else if !client.can_draft
            || req.tool == "send_group_message"
            || req.args.get("mentions").is_some()
        {
            return Err(PERMISSION.into());
        }
        Ok((p, scope, source))
    }
    async fn attachment(&self, client: &Grant) -> Result<Option<Attachment>, String> {
        let Some(path) = &self.path else {
            return Ok(None);
        };
        let root = match (&self.root_id, client.rights.any_file) {
            (None, true) => None,
            (Some(id), false) => Some(
                client
                    .rights
                    .roots
                    .iter()
                    .find(|r| r.id == *id)
                    .ok_or(PERMISSION)?,
            ),
            _ => return Err(PERMISSION.into()),
        };
        Attachment::inspect(root, path, self.kind.as_deref().ok_or(BAD_QUERY)?)
            .await
            .map(Some)
    }
    fn digest(&self, file: &Option<Attachment>, action: bool) -> [u8; 32] {
        let mut h = Sha256::new();
        h.update(
            serde_json::to_vec(&(
                &self.text,
                &self.mentions,
                &self.root_id,
                &self.path,
                &self.kind,
                action,
                self.due_at,
            ))
            .unwrap(),
        );
        if let Some(f) = file {
            h.update(f.digest);
        }
        h.finalize().into()
    }
}

impl Live {
    pub(super) fn invalidate_drafts(&mut self, new: &Registry) -> bool {
        let count = self.drafts.len();
        self.drafts.retain(|d| {
            new.enabled
                && new
                    .grants
                    .iter()
                    .any(|g| g.id == d.owner && self.registry.grants.contains(g))
        });
        self.drafts.len() != count
    }
    pub(super) fn cancel_pending(&mut self) -> bool {
        let mut cancelled = false;
        for d in &mut self.drafts {
            if d.status == Status::Preparing && !d.action {
                d.cancel("网络已断开");
                cancelled = true;
            } else if d.progress.interrupt() {
                d.status = d.progress.status();
                d.record("网络已断开，未完成的发送已中断");
                cancelled = true;
            }
        }
        cancelled
    }
    pub(super) fn prune(&mut self) -> bool {
        let n = self.drafts.len();
        let valid = |id: &str| {
            self.registry
                .grants
                .iter()
                .any(|g| g.id == id && g.active())
        };
        self.drafts.retain(|d| valid(&d.owner));
        self.feeds.retain(|id, _| valid(id));
        let mut changed = n != self.drafts.len();
        for d in &mut self.drafts {
            if d.status == Status::Preparing && d.timed_out() {
                d.status = Status::Expired;
                d.record("提交超时");
                changed = true;
            }
        }
        let n = self.drafts.len();
        self.drafts.retain(|d| {
            let grace = Duration::from_secs(3600);
            let retention = if d.deferred {
                queued::TTL + grace
            } else {
                grace
            };
            d.active() || d.created.elapsed() < retention
        });
        changed || n != self.drafts.len()
    }
    // Invalidate incomplete submissions even if the same address comes online again.
    pub(super) fn on_notice(&mut self, notice: &Notice) -> bool {
        // Even a request that has not yet created its record must not restore a
        // just-recalled excerpt after awaiting SQLite.
        if match notice {
            Notice::Revised { message, .. } => message.recalled,
            Notice::Revisions { messages, .. } => messages.iter().any(|m| m.recalled),
            _ => false,
        } {
            self.version = self.version.wrapping_add(1);
        }
        let mut changed = false;
        self.drafts.retain_mut(|d| {
            let removed = match notice {
                Notice::Room { seat } if d.action && d.scope.key == seat.key() => {
                    seat.state != utalk_core::rooms::State::Active || !seat.room.joined(&seat.me)
                }
                Notice::Revised { key, message } if key == &d.scope.key => {
                    message.recalled && Some(message.id) == d.source()
                }
                Notice::Revisions { key, messages } if key == &d.scope.key => messages
                    .iter()
                    .any(|m| m.recalled && Some(m.id) == d.source()),
                _ => false,
            };
            if removed {
                changed = true;
                return false;
            }
            if let Notice::Room { seat } = notice
                && let Some(g) = &d.group
                && seat.room.id == g.seat.room.id
                && !g.matches(seat)
            {
                if d.status == Status::Preparing {
                    d.cancel(ROOM_CHANGED);
                } else if d.progress.interrupt() {
                    d.status = d.progress.status();
                    d.record(ROOM_CHANGED);
                }
                d.progress.stale = true;
                changed = true;
            }
            let group_author = d.group.as_ref().map(|g| g.seat.me.as_str());
            if d.progress.observe(notice, &d.scope.key, group_author) {
                let next = d.progress.status();
                if next != d.status && !d.progress.busy && !d.progress.active() {
                    d.record(match next {
                        Status::Delivered => "已送达",
                        Status::Partial => "部分失败",
                        Status::Failed => "发送失败",
                        Status::Cancelled => "已撤回，停止补发",
                        _ => "已发出",
                    });
                }
                d.status = next;
                changed = true;
            }
            if d.status == Status::Preparing
                && !d.action
                && d.group.is_none()
                && match notice {
                    Notice::Online { key, peer }
                        if key == &d.scope.key || peer.addr == d.peer.addr =>
                    {
                        key != &d.scope.key || !d.matches_peer(peer)
                    }
                    Notice::Offline { key, .. } => key == &d.scope.key,
                    _ => false,
                }
            {
                d.cancel("接收人已下线或身份有变");
                changed = true;
            }
            true
        });
        changed
    }
    pub(super) fn note_rule(&mut self, id: &str) {
        if let Ok(d) = self.find_draft(id)
            && d.action
            && d.status == Status::Accepted
            && !d
                .actions
                .iter()
                .any(|a| a["action"] == "本机关键词规则匹配")
        {
            d.record("本机关键词规则匹配");
        }
    }
    fn find_draft(&mut self, id: &str) -> Result<&mut Draft, String> {
        self.drafts
            .iter_mut()
            .find(|d| d.id == id)
            .ok_or_else(|| INVALID.into())
    }
}

#[cfg(all(test, windows))]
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
        let (id, selection) = match self.prepare(client, req, epoch, version).await? {
            Work::Reply(v) => return Ok(v),
            Work::Submit(id) => (id, None),
            Work::Retry(id, ids) => (id, Some(ids)),
        };
        let mut guard = InFlight {
            owner: self,
            id: &id,
            armed: selection.is_none(),
        };
        let deferred = selection.is_none() && self.live.lock().unwrap().find_draft(&id)?.deferred;
        let result = if deferred {
            self.enqueue_offline(&id, epoch, version).await
        } else if req.tool == "create_action" {
            self.accept_action(&id, epoch, version).await
        } else {
            self.submit(&id, selection, epoch, version).await
        };
        if let Err(e) = result {
            let mut l = self.live.lock().unwrap();
            let d = l.find_draft(&id)?;
            if d.status == Status::Preparing {
                d.status = Status::Failed;
                d.record("未提交");
            }
            guard.armed = false;
            if matches!(
                e.as_str(),
                DENIED | SOURCE | ROOM_CHANGED | INVALID | RECIPIENT | BAD_QUERY | PERMISSION
            ) {
                return Err(e);
            }
            return Err("提交失败，请查询发送记录并核实接收方、原消息或附件".into());
        }
        guard.armed = false;
        let mut l = self.live.lock().unwrap();
        Ok(l.find_draft(&id)?.summary())
    }

    async fn draft_quote(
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

    async fn prepare(
        &self,
        client: &Grant,
        req: &query::Request,
        epoch: u64,
        version: u64,
    ) -> Result<Work, String> {
        if matches!(&*req.tool, "list_attachment_roots" | "list_group_members") {
            return self.directory_tool(client, req).await.map(Work::Reply);
        }
        if !client.can_draft && !client.rights.can_group && !client.allows("create_action") {
            return Err(PERMISSION.into());
        }
        let action = req.tool == "create_action";
        let creation = if matches!(
            &*req.tool,
            "send_message"
                | "send_reply"
                | "send_group_message"
                | "send_attachment"
                | "create_action"
        ) {
            let (proposal, scope, source) = Proposal::parse(client, req)?;
            let deferred = req.tool == "send_message"
                && !self.live.lock().unwrap().online.contains_key(&scope.key);
            let local = if action || deferred {
                Some(self.action_peer(&scope.key).await?)
            } else {
                None
            };
            let group = if action || deferred {
                None
            } else if scope.key.starts_with("room:") {
                Some(self.group(client, &scope, &proposal.mentions).await?)
            } else {
                let l = self.live.lock().unwrap();
                let (access, policy) = (self.access)().ok_or(DENIED)?;
                if access != epoch || l.version != version || !l.registry.enabled {
                    return Err(DENIED.into());
                }
                let p = recipient(&l, &policy, &scope)?;
                if proposal.path.is_some() && p.native_chat && p.native_file_port.is_none() {
                    return Err("原生文件通道不可用".into());
                }
                None
            };
            let quote = self.draft_quote(&scope.key, source, client.days).await?;
            let file = proposal.attachment(client).await?;
            Some((proposal, scope, quote, group, file, local, deferred))
        } else {
            None
        };

        let mut l = self.live.lock().unwrap();
        let (access, policy) = (self.access)().ok_or(DENIED)?;
        if access != epoch || l.version != version || !l.registry.enabled {
            return Err(DENIED.into());
        }
        if l.prune() {
            self.draft_signal.notify_one();
        }
        if !client.active() {
            return Err(DENIED.into());
        }
        if let Some((p, scope, quote, group, file, local, deferred)) = creation {
            let peer = if let Some(peer) = local {
                if policy.changed(&peer) || policy.blocked(&peer) {
                    return Err(DENIED.into());
                }
                peer
            } else if let Some(g) = &group {
                g.seat.peer()
            } else {
                recipient(&l, &policy, &scope)?.clone()
            };
            let digest = p.digest(&file, action);
            let mut pending = 0;
            let mut mine = 0;
            for d in &l.drafts {
                if d.status == Status::Preparing {
                    pending += 1;
                }
                if d.owner != client.id {
                    continue;
                }
                if d.status == Status::Preparing {
                    mine += 1;
                }
                let same = d.scope.id == scope.id && d.quote == quote && d.digest == digest;
                if p.request_id.is_some() && p.request_id == d.request {
                    return if same {
                        Ok(Work::Reply(d.summary()))
                    } else {
                        Err("request_id 已对应另一条请求".into())
                    };
                }
                if same && !d.timed_out() && p.request_id.is_none() {
                    return Ok(Work::Reply(d.summary()));
                }
            }
            if l.drafts.iter().any(|d| {
                d.owner == client.id
                    && d.status == Status::Preparing
                    && d.scope.id == scope.id
                    && d.quote == quote
                    && d.digest == digest
            }) {
                return Err("已存在相同的发送请求，请使用原 request_id 查询".into());
            }
            if mine >= 8 || pending >= 32 {
                return Err("并发提交过多，请稍后重试".into());
            }
            let draft = Draft {
                id: identifier(),
                owner: client.id.clone(),
                client: client.name.clone(),
                scope,
                peer,
                text: p.text,
                action,
                due_at: p.due_at,
                group,
                attachment: file,
                progress: Progress::default(),
                actions: vec![json!({"at":now(),"action":"收到请求"})],
                attempt: 0,
                tool: req.tool.clone(),
                error: None,
                quote,
                request: p.request_id,
                digest,
                created: Instant::now(),
                deferred,
                created_at: now(),
                status: Status::Preparing,
            };
            let id = draft.id.clone();
            if l.drafts.iter().filter(|d| d.owner == client.id).count() >= 50 {
                let pos = l
                    .drafts
                    .iter()
                    .rposition(|d| d.owner == client.id && !d.active())
                    .ok_or("请等待当前请求完成")?;
                l.drafts.remove(pos);
            }
            l.drafts.push_front(draft);
            self.draft_signal.notify_one();
            return Ok(Work::Submit(id));
        }

        let args = req.args.as_object().ok_or(BAD_QUERY)?;
        let permitted = |d: &Draft| {
            d.owner == client.id && !policy.changed(&d.peer) && !policy.blocked(&d.peer)
        };
        match &*req.tool {
            "list_sends" if args.is_empty() => {
                let items: Vec<_> = l
                    .drafts
                    .iter()
                    .filter(|d| permitted(d))
                    .map(|d| d.describe(false))
                    .collect();
                Ok(Work::Reply(json!({"items":items})))
            }

            "get_send_status" if args.len() == 1 => {
                let id = args
                    .get("send_id")
                    .and_then(Value::as_str)
                    .ok_or(BAD_QUERY)?;
                let d = l.find_draft(id)?;
                if !permitted(d) {
                    return Err(INVALID.into());
                }
                Ok(Work::Reply(d.summary()))
            }
            "retry_send" if args.len() == 2 => {
                let id = args
                    .get("send_id")
                    .and_then(Value::as_str)
                    .ok_or(BAD_QUERY)?;
                let members: Vec<String> =
                    serde_json::from_value(args.get("members").ok_or(BAD_QUERY)?.clone())
                        .map_err(|_| BAD_QUERY)?;
                let d = l.find_draft(id)?;
                if !permitted(d)
                    || !client.rights.can_group
                    || !client.rights.can_members
                    || !client.allows(&d.tool)
                    || d.group.is_none()
                    || d.action
                    || !(1..=128).contains(&members.len())
                    || d.progress.stale
                    || d.progress.busy
                    || d.attempt == 0
                {
                    return Err(INVALID.into());
                }
                Ok(Work::Retry(id.to_owned(), members))
            }
            _ => Err(BAD_QUERY.into()),
        }
    }

    fn update(&self, id: &str, change: impl FnOnce(&mut Draft)) {
        if let Ok(d) = self.live.lock().unwrap().find_draft(id) {
            change(d);
            self.draft_signal.notify_one();
        }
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

    pub(super) fn desktop_drafts(&self) -> Result<Vec<Value>, String> {
        let mut l = self.store.live.lock().unwrap();
        let (_, policy) = (self.store.access)().ok_or(DENIED)?;
        l.prune();
        l.drafts
            .retain(|d| !policy.changed(&d.peer) && !policy.blocked(&d.peer));
        Ok(l.drafts.iter().map(Draft::desktop).collect())
    }
}

impl Store {
    async fn submit(
        self: &Arc<Self>,
        id: &str,
        selection: Option<Vec<String>>,
        epoch: u64,
        version: u64,
    ) -> Result<(), String> {
        let (proposal, days, handle) = {
            let mut l = self.live.lock().unwrap();
            if (self.access)().map(|a| a.0) != Some(epoch)
                || l.version != version
                || !l.registry.enabled
            {
                return Err(DENIED.into());
            }
            l.prune();
            let d = l.find_draft(id)?.clone();
            if d.action
                || selection.is_none() != (d.status == Status::Preparing)
                || d.progress.busy
                || d.progress.stale
            {
                return Err(INVALID.into());
            }
            let grant = l
                .registry
                .grants
                .iter()
                .find(|g| g.id == d.owner && g.accepts(&d.scope))
                .ok_or(DENIED)?;
            (d, grant.days, l.handle.clone().ok_or(RECIPIENT)?)
        };
        let mut text = proposal.text.clone();
        if proposal.attachment.is_some() && text.trim().is_empty() {
            text.clear()
        } else {
            validate(&text)?;
        }
        // Re-open and hash without preventing the owner from revoking access.
        let needs_file = proposal.progress.needs_file(selection.as_deref());
        let file = match proposal.attachment.as_ref().filter(|_| needs_file) {
            Some(f) => match f.verified().await {
                Ok(file) => Some(file),
                Err(e) => {
                    let mut l = self.live.lock().unwrap();
                    if let Ok(d) = l.find_draft(id)
                        && d.status == Status::Preparing
                    {
                        d.cancel("文件变化或不可用");
                        d.error = Some(e.clone());
                        self.draft_signal.notify_one();
                    }
                    return Err(e);
                }
            },
            None => None,
        };
        let durable = proposal
            .group
            .as_ref()
            .is_some_and(|g| g.seat.native.is_some())
            && proposal
                .attachment
                .as_ref()
                .is_some_and(|a| a.kind == "file");
        let checked = if durable && needs_file && proposal.progress.card.is_none() {
            let offer = utalk_core::CheckedOffer::inspect(file.as_ref().ok_or(INVALID)?.path())
                .await
                .map_err(|_| "无法核实群附件")?;
            if offer.snapshot().digest != proposal.attachment.as_ref().ok_or(INVALID)?.digest {
                return Err("附件内容已变更".into());
            }
            Some(offer)
        } else {
            None
        };
        let _guard = self.changes.lock().await;
        let original = self
            .draft_quote(&proposal.scope.key, proposal.source(), days)
            .await;
        let mut post = None;
        if let Some(g) = &proposal.group {
            let room = &g.seat.room;
            let book = self.db.book().await.map_err(|_| STORAGE)?;
            if !book.seats.get(&room.id).is_some_and(|s| g.matches(s)) {
                return Err(ROOM_CHANGED.into());
            }
            let target = crate::rooms::Target {
                id: room.id.clone(),
                version: room.version,
            };
            post = Some(
                crate::rooms::compose_post(
                    &self.db,
                    target,
                    g.text(&text),
                    proposal.source(),
                    g.mentions.clone(),
                )
                .await?,
            );
        }
        let (batch, progress) = {
            let mut l = self.live.lock().unwrap();
            let (access, policy) = (self.access)().ok_or(DENIED)?;
            if access != epoch || l.version != version || !l.registry.enabled {
                return Err(DENIED.into());
            }
            l.prune();
            let matches = proposal.group.is_some()
                || recipient(&l, &policy, &proposal.scope).is_ok_and(|p| proposal.matches_peer(p));
            let d = l.find_draft(id)?;
            if d.attempt != proposal.attempt
                || d.action
                || selection.is_none() != (d.status == Status::Preparing)
                || d.progress.busy
                || d.progress.stale
            {
                return Err(INVALID.into());
            }
            if !matches || original.as_ref() != Ok(&proposal.quote) {
                if selection.is_none() {
                    d.cancel("接收人或引用已变化");
                }
                self.draft_signal.notify_one();
                return Err(if matches { SOURCE } else { RECIPIENT }.into());
            }
            let inline = proposal.group.is_none()
                && proposal.peer.native_chat
                && proposal
                    .attachment
                    .as_ref()
                    .is_some_and(|a| a.kind == "image");
            // Late receipts can change the failed parts during file verification.
            // Never turn a text-only retry into an attachment send.
            if needs_file != d.progress.needs_file(selection.as_deref()) {
                return Err(INVALID.into());
            }
            let mut batch = d.progress.begin(
                d.group.as_ref(),
                !text.is_empty() && !inline,
                file.is_some(),
                selection.as_deref(),
            )?;
            if d.group.as_ref().is_some_and(|g| g.seat.native.is_some())
                && d.attachment.as_ref().is_some_and(|a| a.kind == "image")
            {
                d.progress.merge_inline(&mut batch);
            }

            d.attempt += 1;
            d.record(if selection.is_some() {
                "重试所选失败成员"
            } else {
                "已授权发送"
            });
            d.status = Status::Sending;
            d.text = text.clone();
            d.error = None;
            self.draft_signal.notify_one();
            (batch, d.progress.clone())
        };
        let dispatch = send::Dispatch {
            owner: self,
            handle: &handle,
            proposal: &proposal,
            batch,
            file,
            checked,
            card: progress.card,
            post,
            text,
        };
        let mut active = InFlight {
            owner: self,
            id,
            armed: true,
        };
        let result = dispatch.run().await;
        active.armed = false;
        self.update(id, |d| {
            d.progress.busy = false;
            if let Err(e) = &result {
                d.error = Some(e.clone());
                d.record("部分或全部提交失败");
            }
            d.status = d.progress.status();
        });

        // Return the tracking ID even if the wire submission failed.
        // Detailed OS errors stay in the desktop record.
        Ok(())
    }
}

#[tauri::command]
pub(crate) async fn mcp_retry_send(
    bridge: State<'_, Bridge>,
    send_id: String,
    members: Vec<String>,
) -> Result<(), String> {
    let epoch = (bridge.store.access)().ok_or(DENIED)?.0;
    let version = bridge.store.live.lock().unwrap().version;
    bridge
        .store
        .submit(&send_id, Some(members), epoch, version)
        .await
}

#[tauri::command]
pub(crate) fn mcp_sends(bridge: State<'_, Bridge>) -> Result<Vec<Value>, String> {
    bridge.desktop_drafts()
}

pub(crate) async fn monitor(app: tauri::AppHandle) {
    let app = Arc::new(app);
    let bridge = app.state::<Bridge>();
    // Let wire retries emit the same journal update as a desktop retry without
    // retaining the application (which owns the bridge) inside the store.
    bridge.store.live.lock().unwrap().desktop = Arc::downgrade(&app);
    loop {
        let signal = tokio::time::timeout(
            Duration::from_secs(15),
            bridge.store.draft_signal.notified(),
        )
        .await
        .is_ok();
        bridge.store.run_rules().await;
        bridge.store.flush_offline().await;
        let (changed, actions) = {
            let mut l = bridge.store.live.lock().unwrap();
            (l.prune(), std::mem::take(&mut l.actions_changed))
        };
        if signal || changed {
            let _ = app.emit("mcp-sends", ());
        }
        if actions {
            let _ = app.emit("utalk-reminder", ());
        }
    }
}
