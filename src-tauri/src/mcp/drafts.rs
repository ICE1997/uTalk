//! Drafts are local, short-lived proposals. Only desktop commands can submit one.
//! The MCP response never includes edits, message text, device addresses or credentials.
use super::*;
use std::time::{Duration, Instant};
use tauri::{Emitter, Manager};
use utalk_core::{Handle, Quote};

#[cfg(all(test, windows))]
mod tests;

const TTL: Duration = Duration::from_secs(15 * 60);
const INVALID: &str = "草稿不存在、已处理或已失效";
const RECIPIENT: &str = "仅支持已授权的在线 uTalk 安全单聊和内网通原生单聊，请核实接收人";
const SOURCE: &str = "原消息已变化、不可引用或超出授权范围";
pub(super) const TOOLS: [&str; 5] = [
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
    Cancelled,
    Rejected,
    Expired,
}

#[derive(Clone)]
pub(super) struct Draft {
    id: String,
    owner: String,
    client: String,
    scope: Scope,
    peer: Peer,
    text: String,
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
        let mut data = json!({
            "draft_id": self.id, "conversation_id": self.scope.id, "status": self.status,
            "created_at": self.created_at, "expires_at": self.expires()
        });
        if let Some(id) = self.source() {
            data["reference"] = json!(format!("utalk:{}:{id}", self.scope.id));
        }
        data
    }
    fn desktop(&self) -> Value {
        let protocol = if self.peer.native_chat {
            "内网通原生"
        } else {
            "uTalk 安全连接"
        };
        json!({
            "id": self.id, "client": self.client, "key": self.scope.key, "name": self.peer.nick,
            "address": self.peer.addr.to_string(), "protocol": protocol,
            "text": self.text, "quote": self.quote.as_ref().map(|q| &q.excerpt), "source": self.source(),
            "created_at": self.created_at, "expires_at": self.expires(), "status": self.status
        })
    }
    fn active(&self) -> bool {
        matches!(
            self.status,
            Status::Pending | Status::Sending | Status::Sent
        )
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
    text: String,
    request_id: Option<String>,
}

impl Proposal {
    fn parse(client: &Grant, req: &query::Request) -> Result<(Self, Scope, Option<i64>), String> {
        let p: Self = serde_json::from_value(req.args.clone()).map_err(|_| BAD_QUERY)?;
        validate(&p.text)?;
        if let Some(key) = &p.request_id
            && (key.is_empty()
                || key.len() > 64
                || !key
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_')))
        {
            return Err(BAD_QUERY.into());
        }
        let (id, source) = match (&*req.tool, &p.conversation_id, &p.reference) {
            ("draft_message", Some(id), None) => (id.as_str(), None),
            ("draft_reply", None, Some(r)) => {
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
            .find(|s| s.id == id && !s.key.starts_with("room:"))
            .ok_or(BAD_QUERY)?
            .clone();
        Ok((p, scope, source))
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
            if d.status == Status::Pending {
                d.status = Status::Cancelled;
                cancelled = true;
            }
        }
        cancelled
    }
    pub(super) fn prune(&mut self) -> bool {
        let mut changed = false;
        for d in &mut self.drafts {
            if d.status == Status::Pending && d.timed_out() {
                d.status = Status::Expired;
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
            if d.status == Status::Pending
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
                d.status = Status::Cancelled;
                changed = true;
            }
            true
        });
        changed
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
        if !client.can_draft {
            return Err("此客户端没有创建草稿的权限，请在 uTalk 中单独授权".into());
        }
        let creation = if matches!(&*req.tool, "draft_message" | "draft_reply") {
            let (proposal, scope, source) = Proposal::parse(client, req)?;
            {
                let l = self.live.lock().unwrap();
                let (access, policy) = (self.access)().ok_or(DENIED)?;
                if access != epoch || l.version != version || !l.registry.enabled {
                    return Err(DENIED.into());
                }
                recipient(&l, &policy, &scope)?;
            }
            let quote = self.draft_quote(&scope.key, source, client.days).await?;
            Some((proposal, scope, quote))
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
        if let Some((p, scope, quote)) = creation {
            let peer = recipient(&l, &policy, &scope)?.clone();
            let digest: [u8; 32] = Sha256::digest(p.text.as_bytes()).into();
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
                    .map(Draft::summary)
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
                    d.status = Status::Cancelled;
                    self.draft_signal.notify_one();
                }
                Ok(d.summary())
            }
            _ => Err(BAD_QUERY.into()),
        }
    }

    fn mark(&self, id: &str, status: Status) {
        let mut l = self.live.lock().unwrap();
        if let Ok(d) = l.find_draft(id)
            && matches!(d.status, Status::Sending | Status::Sent)
        {
            d.status = status;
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
        let mut l = self.store.live.lock().unwrap();
        (self.store.access)().ok_or(DENIED)?;
        l.prune();
        let d = l.find_draft(id)?;
        if d.status != Status::Pending {
            return Err(INVALID.into());
        }
        d.status = Status::Rejected;
        self.store.draft_signal.notify_one();
        Ok(())
    }

    pub(super) async fn approve(
        &self,
        handle: &Handle,
        id: String,
        text: String,
    ) -> Result<(), String> {
        validate(&text)?;
        let _guard = self.changes.lock().await;
        let (proposal, days, epoch) = {
            let mut l = self.store.live.lock().unwrap();
            let (epoch, _) = (self.store.access)().ok_or(DENIED)?;
            l.prune();
            let d = l.find_draft(&id)?.clone();
            if d.status != Status::Pending {
                return Err(INVALID.into());
            }
            let grant = l
                .registry
                .grants
                .iter()
                .find(|g| g.can_draft && g.id == d.owner && g.scopes.contains(&d.scope))
                .ok_or(DENIED)?;
            (d, grant.days, epoch)
        };
        let original = self
            .store
            .draft_quote(&proposal.scope.key, proposal.source(), days)
            .await;
        // An authenticated MCP client may cancel while the desktop is checking the
        // source. This is the single commit point. Only the reviewed body can change.
        {
            let mut l = self.store.live.lock().unwrap();
            let (access, policy) = (self.store.access)().ok_or(DENIED)?;
            if epoch != access || !l.registry.enabled {
                return Err(DENIED.into());
            }
            l.prune();
            let matches =
                recipient(&l, &policy, &proposal.scope).is_ok_and(|p| proposal.matches_peer(p));
            let d = l.find_draft(&id)?;
            if d.status != Status::Pending {
                return Err(INVALID.into());
            }
            if !matches || original.as_ref() != Ok(&proposal.quote) {
                d.status = Status::Cancelled;
                self.store.draft_signal.notify_one();
                return Err(if matches { SOURCE } else { RECIPIENT }.into());
            }
            d.status = Status::Sending;
            d.text = text.clone();
            self.store.draft_signal.notify_one();
        }
        let receipt = handle
            .tracked_text_for(&proposal.peer, text, proposal.quote)
            .await
            .map_err(|e| {
                self.store.mark(&id, Status::Failed);
                e.to_string()
            })?;
        self.store.mark(&id, Status::Sent);
        let store = Arc::downgrade(&self.store);
        tokio::spawn(async move {
            let delivered = receipt.await.is_ok();
            if let Some(store) = store.upgrade() {
                store.mark(
                    &id,
                    if delivered {
                        Status::Delivered
                    } else {
                        Status::Failed
                    },
                );
            }
        });
        Ok(())
    }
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
    bridge: State<'_, Bridge>,
    state: State<'_, crate::Connection>,
    id: String,
    text: String,
) -> Result<(), String> {
    let handle = crate::node(&state).await?;
    bridge.approve(&handle, id, text).await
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
