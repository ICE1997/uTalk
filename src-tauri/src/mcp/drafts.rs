//! Drafts are local, short-lived proposals. Only desktop commands can submit one.
//! The MCP response never includes edits, message text, device addresses or credentials.
use super::*;
use std::time::{Duration, Instant};
use tauri::{Emitter, Manager};
use utalk_core::{Handle, Quote};
mod action;
mod group;
mod progress;
mod send;
use attachments::Attachment;
use group::{Group, PERMISSION, ROOM_CHANGED};
use progress::Progress;

#[cfg(all(test, windows))]
mod attachment_tests;
#[cfg(all(test, windows))]
mod group_tests;
#[cfg(all(test, windows))]
mod tests;

const TTL: Duration = Duration::from_secs(15 * 60);
const INVALID: &str = "草稿不存在、已处理或已失效";
const RECIPIENT: &str = "仅支持已授权的在线 uTalk 安全单聊和内网通原生单聊，请核实接收人";
const SOURCE: &str = "原消息已变化、不可引用或超出授权范围";
pub(super) const TOOLS: [&str; 10] = [
    "draft_action",
    "list_group_members",
    "draft_group_message",
    "list_attachment_roots",
    "draft_attachment",
    "draft_message",
    "draft_reply",
    "get_draft_status",
    "list_drafts",
    "cancel_draft",
];

#[derive(Serialize, PartialEq, Clone, Copy, Debug)]
#[serde(rename_all = "lowercase")]
enum Status {
    Pending,
    Sending,
    Sent,
    Delivered,
    Failed,
    Partial,
    Cancelled,
    Rejected,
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
    status: Status,
}

impl Draft {
    fn expires(&self) -> i64 {
        self.created_at + TTL.as_millis() as i64
    }
    fn timed_out(&self) -> bool {
        self.created.elapsed() >= TTL || now() >= self.expires()
    }
    fn source(&self) -> Option<i64> {
        self.quote.as_ref().and_then(|q| q.local)
    }
    fn summary(&self) -> Value {
        self.describe(true)
    }
    fn describe(&self, details: bool) -> Value {
        let mut data = json!({
            "draft_id": self.id, "conversation_id": self.scope.id, "status": self.status,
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
            "id": self.id, "client": self.client, "key": self.scope.key, "name": self.peer.nick,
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
        self.status == Status::Pending || self.progress.active()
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
        let action = req.tool == "draft_action";
        if action {
            if req.args.get("mentions").is_some() || !client.allows("draft_action") {
                return Err(PERMISSION.into());
            }
            action::validate_action(&p.text, p.due_at)?;
        } else if req.args.get("due_at").is_some() {
            return Err(BAD_QUERY.into());
        }
        let attachment = req.tool == "draft_attachment";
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
                || p.root_id.is_none()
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
            ("draft_message" | "draft_group_message" | "draft_attachment", Some(id), None) => {
                (id.as_str(), None)
            }
            ("draft_reply" | "draft_action", None, Some(r)) => {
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
            if !client.rights.can_group || req.tool == "draft_message" {
                return Err(PERMISSION.into());
            }
        } else if !client.can_draft
            || req.tool == "draft_group_message"
            || req.args.get("mentions").is_some()
        {
            return Err(PERMISSION.into());
        }
        Ok((p, scope, source))
    }
    async fn attachment(&self, client: &Grant) -> Result<Option<Attachment>, String> {
        let Some(id) = &self.root_id else {
            return Ok(None);
        };
        let root = client
            .rights
            .roots
            .iter()
            .find(|r| r.id == *id)
            .ok_or(PERMISSION)?;
        Attachment::inspect(
            root,
            self.path.as_deref().ok_or(BAD_QUERY)?,
            self.kind.as_deref().ok_or(BAD_QUERY)?,
        )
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
            if d.status == Status::Pending && !d.action {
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
            if d.status == Status::Pending && d.timed_out() {
                d.status = Status::Expired;
                d.record("待审已过期");
                changed = true;
            }
        }
        let n = self.drafts.len();
        self.drafts
            .retain(|d| d.active() || d.created.elapsed() < Duration::from_secs(3600));
        changed || n != self.drafts.len()
    }
    // Invalidate pending approvals even if the same address comes online again.
    pub(super) fn on_notice(&mut self, notice: &Notice) -> bool {
        // Even a request that has not yet inserted its draft must not restore a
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
                if d.status == Status::Pending {
                    d.cancel(ROOM_CHANGED);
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
            if d.status == Status::Pending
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
            && d.status == Status::Pending
            && d.actions.len() == 1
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

impl Store {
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

    pub(super) async fn draft_command(
        &self,
        client: &Grant,
        req: &query::Request,
        epoch: u64,
        version: u64,
    ) -> Result<Value, String> {
        if matches!(&*req.tool, "list_attachment_roots" | "list_group_members") {
            return self.directory_tool(client, req).await;
        }
        if !client.can_draft && !client.rights.can_group && !client.allows("draft_action") {
            return Err(PERMISSION.into());
        }
        let action = req.tool == "draft_action";
        let creation = if matches!(
            &*req.tool,
            "draft_message"
                | "draft_reply"
                | "draft_group_message"
                | "draft_attachment"
                | "draft_action"
        ) {
            let (proposal, scope, source) = Proposal::parse(client, req)?;
            let local = if action {
                Some(self.action_peer(&scope.key).await?)
            } else {
                None
            };
            let group = if action {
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
                if proposal.root_id.is_some() && p.native_chat && p.native_file_port.is_none() {
                    return Err("原生文件通道不可用".into());
                }
                None
            };
            let quote = self.draft_quote(&scope.key, source, client.days).await?;
            let file = proposal.attachment(client).await?;
            Some((proposal, scope, quote, group, file, local))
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
        if let Some((p, scope, quote, group, file, local)) = creation {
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
                if d.status == Status::Pending {
                    pending += 1;
                }
                if d.owner != client.id {
                    continue;
                }
                if d.status == Status::Pending {
                    mine += 1;
                }
                let same = d.scope.id == scope.id && d.quote == quote && d.digest == digest;
                if p.request_id.is_some() && p.request_id == d.request {
                    return if same {
                        Ok(d.summary())
                    } else {
                        Err("request_id 已对应另一条草稿".into())
                    };
                }
                if same && !d.timed_out() && p.request_id.is_none() {
                    return Ok(d.summary());
                }
            }
            if l.drafts.iter().any(|d| {
                d.owner == client.id
                    && d.status == Status::Pending
                    && d.scope.id == scope.id
                    && d.quote == quote
                    && d.digest == digest
            }) {
                return Err("已存在相同的待审草稿，请使用原 request_id 查询".into());
            }
            if mine >= 8 || pending >= 32 {
                return Err("待审批草稿已满，请先在 uTalk 中处理".into());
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
                actions: vec![json!({"at":now(),"action":"提交审批"})],
                error: None,
                quote,
                request: p.request_id,
                digest,
                created: Instant::now(),
                created_at: now(),
                status: Status::Pending,
            };
            let result = draft.summary();
            if l.drafts.iter().filter(|d| d.owner == client.id).count() >= 50 {
                let pos = l
                    .drafts
                    .iter()
                    .rposition(|d| d.owner == client.id && !d.active())
                    .ok_or("请等待草稿处理完成")?;
                l.drafts.remove(pos);
            }
            l.drafts.push_front(draft);
            l.announce_draft = true;
            self.draft_signal.notify_one();
            return Ok(result);
        }

        let args = req.args.as_object().ok_or(BAD_QUERY)?;
        let permitted = |d: &Draft| {
            d.owner == client.id && !policy.changed(&d.peer) && !policy.blocked(&d.peer)
        };
        match &*req.tool {
            "list_drafts" if args.is_empty() => {
                let items: Vec<_> = l
                    .drafts
                    .iter()
                    .filter(|d| permitted(d))
                    .map(|d| d.describe(false))
                    .collect();
                Ok(json!({"items":items}))
            }
            "get_draft_status" | "cancel_draft" if args.len() == 1 => {
                let id = args
                    .get("draft_id")
                    .and_then(Value::as_str)
                    .ok_or(BAD_QUERY)?;
                let d = l.find_draft(id)?;
                if !permitted(d) {
                    return Err(INVALID.into());
                }
                if req.tool == "cancel_draft" && d.status != Status::Cancelled {
                    if d.status != Status::Pending {
                        return Err(INVALID.into());
                    }
                    d.cancel("客户端取消");
                    self.draft_signal.notify_one();
                }
                Ok(d.summary())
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
    // A failed delete leaves the original approval intact.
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
        let _guard = self.changes.lock().await;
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
    pub(super) fn reject(&self, id: &str) -> Result<(), String> {
        self.reject_many(&[id.to_owned()]).map(|_| ())
    }
    fn reject_many(&self, ids: &[String]) -> Result<usize, String> {
        if ids.is_empty() || ids.len() > 32 || ids.iter().collect::<HashSet<_>>().len() != ids.len()
        {
            return Err(INVALID.into());
        }
        let mut l = self.store.live.lock().unwrap();
        (self.store.access)().ok_or(DENIED)?;
        l.prune();
        if !ids.iter().all(|id| {
            l.drafts
                .iter()
                .any(|d| d.id == *id && d.status == Status::Pending)
        }) {
            return Err(INVALID.into());
        }
        for d in l.drafts.iter_mut().filter(|d| ids.contains(&d.id)) {
            d.status = Status::Rejected;
            d.record("已拒绝");
        }
        self.store.draft_signal.notify_one();
        Ok(ids.len())
    }
    #[cfg(test)]
    pub(super) async fn approve(
        &self,
        handle: &Handle,
        id: String,
        text: String,
    ) -> Result<(), String> {
        self.review(handle, None, id, Some(text), None).await
    }
    async fn review(
        &self,
        handle: &Handle,
        app: Option<&tauri::AppHandle>,
        id: String,
        edit: Option<String>,
        selection: Option<Vec<String>>,
    ) -> Result<(), String> {
        let (proposal, days, epoch) = {
            let mut l = self.store.live.lock().unwrap();
            let (epoch, _) = (self.store.access)().ok_or(DENIED)?;
            l.prune();
            let d = l.find_draft(&id)?.clone();
            if d.action
                || selection.is_none() != (d.status == Status::Pending)
                || d.progress.busy
                || d.progress.stale
            {
                return Err(INVALID.into());
            }
            let grant = l
                .registry
                .grants
                .iter()
                .find(|g| g.id == d.owner && g.scopes.contains(&d.scope))
                .ok_or(DENIED)?;
            (d, grant.days, epoch)
        };
        let mut text = edit.unwrap_or_else(|| proposal.text.clone());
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
                    let mut l = self.store.live.lock().unwrap();
                    if let Ok(d) = l.find_draft(&id)
                        && d.status == Status::Pending
                    {
                        d.cancel("文件变化或不可用");
                        d.error = Some(e.clone());
                        self.store.draft_signal.notify_one();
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
            .store
            .draft_quote(&proposal.scope.key, proposal.source(), days)
            .await;
        let mut post = None;
        if let Some(g) = &proposal.group {
            let room = &g.seat.room;
            let book = self.store.db.book().await.map_err(|_| STORAGE)?;
            if !book.seats.get(&room.id).is_some_and(|s| g.matches(s)) {
                return Err(ROOM_CHANGED.into());
            }
            let target = crate::rooms::Target {
                id: room.id.clone(),
                version: room.version,
            };
            post = Some(
                crate::rooms::compose_post(
                    &self.store.db,
                    target,
                    g.text(&text),
                    proposal.source(),
                    g.mentions.clone(),
                )
                .await?,
            );
        }
        let (batch, progress) = {
            let mut l = self.store.live.lock().unwrap();
            let (access, policy) = (self.store.access)().ok_or(DENIED)?;
            if access != epoch || !l.registry.enabled {
                return Err(DENIED.into());
            }
            l.prune();
            let matches = proposal.group.is_some()
                || recipient(&l, &policy, &proposal.scope).is_ok_and(|p| proposal.matches_peer(p));
            let d = l.find_draft(&id)?;
            if d.action
                || selection.is_none() != (d.status == Status::Pending)
                || d.progress.busy
                || d.progress.stale
            {
                return Err(INVALID.into());
            }
            if !matches || original.as_ref() != Ok(&proposal.quote) {
                if selection.is_none() {
                    d.cancel("接收人或引用已变化");
                }
                self.store.draft_signal.notify_one();
                return Err(if matches { SOURCE } else { RECIPIENT }.into());
            }
            let inline = proposal.group.is_none()
                && proposal.peer.native_chat
                && proposal
                    .attachment
                    .as_ref()
                    .is_some_and(|a| a.kind == "image");
            // Late receipts can change the failed parts during file verification.
            // Never turn an approved text-only retry into an attachment send.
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
            d.record(if selection.is_some() {
                "确认重试所选失败成员"
            } else if text != d.text {
                "编辑并确认发送"
            } else {
                "确认发送"
            });
            d.status = Status::Sending;
            d.text = text.clone();
            d.error = None;
            self.store.draft_signal.notify_one();
            (batch, d.progress.clone())
        };
        let dispatch = send::Dispatch {
            owner: &self.store,
            handle,
            app,
            proposal: &proposal,
            batch,
            file,
            checked,
            card: progress.card,
            post,
            text,
        };
        let result = dispatch.run().await;
        self.store.update(&id, |d| {
            d.progress.busy = false;
            if let Err(e) = &result {
                d.error = Some(e.clone());
                d.record("部分或全部提交失败");
            }
            d.status = d.progress.status();
        });
        result
    }
}

#[tauri::command]
pub(crate) fn mcp_reject_many(
    bridge: State<'_, Bridge>,
    ids: Vec<String>,
) -> Result<usize, String> {
    bridge.reject_many(&ids)
}
#[tauri::command]
pub(crate) async fn mcp_preview(bridge: State<'_, Bridge>, id: String) -> Result<String, String> {
    let read = || {
        let mut l = bridge.store.live.lock().unwrap();
        let (epoch, policy) = (bridge.store.access)().ok_or(DENIED)?;
        l.prune();
        let d = l.find_draft(&id)?;
        if d.status != Status::Pending || policy.blocked(&d.peer) || policy.changed(&d.peer) {
            return Err(INVALID.to_owned());
        }
        Ok((d.attachment.clone().ok_or(INVALID)?, epoch))
    };
    let (a, epoch) = read()?;
    let data = a.preview().await?;
    if read()?.1 != epoch {
        return Err(DENIED.into());
    }
    Ok(data)
}
#[tauri::command]
pub(crate) async fn mcp_retry(
    app: tauri::AppHandle,
    bridge: State<'_, Bridge>,
    state: State<'_, crate::Connection>,
    id: String,
    members: Vec<String>,
) -> Result<(), String> {
    let handle = crate::node(&state).await?;
    bridge
        .review(&handle, Some(&app), id, None, Some(members))
        .await
}

#[tauri::command]
pub(crate) fn mcp_drafts(bridge: State<'_, Bridge>) -> Result<Vec<Value>, String> {
    bridge.desktop_drafts()
}
#[tauri::command]
pub(crate) fn mcp_reject(bridge: State<'_, Bridge>, id: String) -> Result<(), String> {
    bridge.reject(&id)
}
#[tauri::command]
pub(crate) async fn mcp_approve(
    app: tauri::AppHandle,
    bridge: State<'_, Bridge>,
    state: State<'_, crate::Connection>,
    id: String,
    text: String,
    due_at: Option<i64>,
) -> Result<(), String> {
    let action = bridge.store.live.lock().unwrap().find_draft(&id)?.action;
    if action {
        bridge.accept_action(&id, text, due_at).await?;
        let _ = app.emit("utalk-reminder", ());
        return Ok(());
    }
    if due_at.is_some() {
        return Err(INVALID.into());
    }
    let handle = crate::node(&state).await?;
    bridge
        .review(&handle, Some(&app), id, Some(text), None)
        .await
}

// A coalesced event carries no private content. Each reader goes through the lock guard.
pub(crate) async fn monitor(app: tauri::AppHandle) {
    let bridge = app.state::<Bridge>();
    loop {
        let signal = tokio::time::timeout(
            Duration::from_secs(15),
            bridge.store.draft_signal.notified(),
        )
        .await
        .is_ok();
        bridge.store.run_rules().await;
        let (changed, announce) = {
            let mut l = bridge.store.live.lock().unwrap();
            let changed = l.prune();
            let announce = std::mem::take(&mut l.announce_draft)
                && l.drafts.iter().any(|d| d.status == Status::Pending);
            (changed, announce)
        };
        if signal || changed {
            let _ = app.emit("mcp-drafts", ());
        }
        if announce && (bridge.store.access)().is_some() {
            #[cfg(windows)]
            crate::tray::approval(&app);
        }
    }
}
