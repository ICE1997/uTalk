//! Desktop-authored deferred items. MCP owns its own authorization and claims.
use crate::{Error, Result, delivery::Context, queue::Queue};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};
use tokio::sync::oneshot;
use utalk_core::{CheckedOffer, FileSnapshot, Peer, secure::Policy};
use utalk_storage::{
    journal::{ECHO_KEY, peer_key},
    outbox::{AttachmentFailure, Entry, Next, SubmissionMode},
};

/// Online-only actions may not overtake a pending first handoff. Callers
/// must keep this guard through submission, not through receipt or download.
pub async fn immediate_turn(
    handoffs: &crate::Handoffs,
    db: &utalk_storage::History,
    key: &str,
) -> Result<tokio::sync::OwnedMutexGuard<()>> {
    let turn = handoffs.direct(key).await;
    if db.has_pending(key).await? {
        return Err(Error::Invalid("请先处理该会话的待发消息"));
    }
    Ok(turn)
}

pub async fn prepare_choices(paths: Vec<std::path::PathBuf>) -> Result<Vec<FileSnapshot>> {
    if paths.len() > 32 {
        return Err(Error::Invalid("每批最多选择 32 项"));
    }
    let mut files = Vec::new();
    for path in paths {
        let checked = CheckedOffer::inspect(&path).await.map_err(Error::Inspect)?;
        files.push(checked.snapshot().clone());
    }
    Ok(files)
}

pub fn selected(
    choices: &[(String, FileSnapshot)],
    tokens: &[String],
) -> Result<Vec<FileSnapshot>> {
    if tokens.is_empty() || tokens.len() > 32 {
        return Err(Error::Invalid("每批请选择 1 到 32 项"));
    }
    let mut files = vec![];
    let mut entries = 0;
    for (i, token) in tokens.iter().enumerate() {
        let (_, f) = choices
            .iter()
            .find(|(t, _)| t == token && !tokens[..i].contains(t))
            .ok_or(Error::Invalid("选择已失效，请重新添加文件"))?;
        entries += f.items.unwrap_or_default();
        if entries > 10000 {
            return Err(Error::Invalid("每批文件夹合计最多 10000 项"));
        }
        files.push(f.clone())
    }
    Ok(files)
}

pub fn check_recipient(policy: &Policy, bot: &str, key: &str, peer: &Peer) -> Result<()> {
    if peer.changed || policy.blocked(peer) || policy.changed(peer) {
        return Err(Error::Blocked);
    }
    if key != ECHO_KEY && !peer_key(peer).is_ok_and(|live| live == key) {
        return Err(Error::Invalid("会话与设备身份不匹配"));
    }
    if key == ECHO_KEY
        && (!peer.addr.ip().is_loopback() || peer.fingerprint.as_deref() != Some(bot))
    {
        return Err(Error::Invalid("回声助手身份不匹配，请重新开启本机测试"));
    }
    Ok(())
}

fn available(p: &Peer, folder: bool) -> bool {
    if p.changed {
        return false;
    }
    if p.fingerprint.is_some() {
        return !folder || p.folders;
    }
    p.nwt_uid.is_some()
        && if folder {
            p.native_info.folder_port.is_some()
        } else {
            p.native_file_port.is_some()
        }
}

#[derive(Default)]
pub(crate) struct Routes(HashMap<String, Arc<Route>>);

// The journal can replace a live address while a file is being hashed.
// Revoke the old route permanently; a later reconnect starts a new lease.
#[derive(Default)]
struct Route {
    live: Mutex<Option<Peer>>,
}

impl Route {
    fn peer(&self) -> Result<Peer> {
        self.live.lock().unwrap().clone().ok_or(Error::Offline)
    }
}

fn same_recipient(a: &Peer, b: &Peer) -> bool {
    a.addr == b.addr
        && a.fingerprint == b.fingerprint
        && a.nwt_uid == b.nwt_uid
        && a.node == b.node
        && a.user == b.user
        && a.host == b.host
        && a.client == b.client
        && !a.changed
        && !b.changed
}

pub(crate) struct Batch {
    route: Arc<Route>,
    files: bool,
    folders: bool,
    manual: Vec<(i64, oneshot::Sender<Result<()>>)>,
}

impl Routes {
    // Explicit retries use the very same worker as automatic dispatch, even
    // across address changes. A revoked batch drops its reply channels.
    pub fn manual(
        &self,
        queue: &Queue<String, Batch>,
        key: &str,
        expected: &Peer,
        id: i64,
    ) -> Result<oneshot::Receiver<Result<()>>> {
        let route = self.0.get(key).ok_or(Error::Offline)?;
        if !same_recipient(&route.peer()?, expected) {
            return Err(Error::RouteChanged);
        }
        let (tx, rx) = oneshot::channel();
        queue.push(key.to_owned(), |pending| {
            let mut batch = Batch::coalesce(route, pending);
            batch.manual.push((id, tx));
            batch
        });
        Ok(rx)
    }

    pub fn offline(&mut self, key: &str) {
        if let Some(route) = self.0.remove(key) {
            *route.live.lock().unwrap() = None;
        }
    }

    pub fn online(&mut self, queue: &Queue<String, Batch>, key: &str, p: &Peer) {
        if p.changed {
            self.offline(key);
            return;
        }
        let previous = self
            .0
            .get(key)
            .and_then(|r| r.peer().ok())
            .filter(|old| same_recipient(old, p));
        if previous.is_none() {
            self.offline(key);
        }
        let route = self.0.entry(key.to_owned()).or_default();
        *route.live.lock().unwrap() = Some(p.clone());

        // Broadcast refreshes must not re-invite interrupted transfers.
        let gained = |folder| {
            key != ECHO_KEY
                && available(p, folder)
                && !previous.as_ref().is_some_and(|old| available(old, folder))
        };
        let text = p.native_chat || p.fingerprint.is_some();
        let (files, folders) = (gained(false), gained(true));
        if text || files || folders {
            queue.push(key.to_owned(), |pending| {
                let mut batch = Batch::coalesce(route, pending);
                batch.files |= files;
                batch.folders |= folders;
                batch
            });
        }
    }

    pub fn wake(&self, queue: &Queue<String, Batch>, key: &str) {
        if let Some(route) = self.0.get(key) {
            queue.push(key.to_owned(), |pending| Batch::coalesce(route, pending));
        }
    }
}

impl Batch {
    fn coalesce(route: &Arc<Route>, pending: Option<Self>) -> Self {
        pending
            .filter(|prev| Arc::ptr_eq(route, &prev.route))
            .unwrap_or_else(|| Self {
                route: route.clone(),
                files: false,
                folders: false,
                manual: Vec::new(),
            })
    }
}

mod content;

pub(crate) async fn run(ctx: Arc<Context>, key: String, batch: Batch) {
    let route = &batch.route;
    for (id, reply) in batch.manual {
        if !reply.is_closed() {
            let _turn = tokio::select! {
                _ = ctx.cancelled() => return,
                turn = ctx.handoffs.direct(&key) => turn,
            };
            let _ = reply.send(manual(&ctx, route, &key, id).await);
        }
    }
    // A turn covers what is waiting now, at least the 32-entry capacity: a
    // relocation merge can leave more. An insertion carries its own wakeup.
    // Scanning by ID avoids racing independent text and file drains.
    let retries = (batch.files, batch.folders);
    let turns = ctx.db.waiting_count(&key).await.unwrap_or(0).max(32);
    let mut previous = None;
    for _ in 0..turns {
        let _turn = tokio::select! {
            _ = ctx.cancelled() => return,
            turn = ctx.handoffs.direct(&key) => turn,
        };
        let Ok(peer) = route.peer() else { return };
        if ctx.authorize(&key, &peer).is_err() {
            return;
        }
        let (id, next) = match ctx.db.next_pending(&key, &peer, retries).await {
            Ok(Some(next)) => next,
            Ok(None) => return,
            Err(e) => return ctx.warn(e),
        };
        if next == Next::Mcp {
            ctx.events.wake_mcp();
            return;
        }
        // A missing channel or an unsubmitted claim stays at the head. Only a
        // subsequent route change, cancellation or commit should wake it.
        if previous == Some(id) || !ready(&peer, next) {
            return;
        }
        previous = Some(id);
        let result = submit(&ctx, route, &key, id, SubmissionMode::Automatic, Some(next)).await;
        ctx.events.changed(&key);
        if let Err(Error::Storage(e)) = result {
            return ctx.warn(e);
        }
    }
}

fn ready(peer: &Peer, next: Next) -> bool {
    let text = peer.native_chat || peer.fingerprint.is_some();
    match next {
        Next::Mcp => false,
        Next::Text => text,
        Next::Rich { images } => text && (!images || available(peer, false)),
        Next::File { folder, .. } => available(peer, folder),
    }
}

async fn manual(ctx: &Context, route: &Route, key: &str, id: i64) -> Result<()> {
    let peer = route.peer()?;
    ctx.authorize(key, &peer)?;
    if let Some((first, _)) = ctx.db.next_pending(key, &peer, (false, false)).await?
        && first < id
    {
        return Err(Error::Invalid("请先处理前面的待发消息"));
    }
    submit(ctx, route, key, id, SubmissionMode::Manual, None).await
}

async fn submit(
    ctx: &Context,
    route: &Route,
    key: &str,
    id: i64,
    mode: SubmissionMode,
    next: Option<Next>,
) -> Result<()> {
    let peer = route.peer()?;
    ctx.authorize(key, &peer)?;
    if key != ECHO_KEY
        && matches!(next, None | Some(Next::File { .. }))
        && let Some((_, snapshot)) = ctx.db.pending_files(key, &peer, Some(id)).await?.pop()
    {
        return dispatch(ctx, key, route, id, &snapshot, mode).await;
    }
    let entry = match next {
        Some(Next::Text) => ctx
            .db
            .claim_waiting_text(key, &peer, id)
            .await?
            .map(|(_, text)| Entry::Text { text, reply: None }),
        Some(Next::Mcp | Next::File { .. }) => None,
        Some(Next::Rich { .. }) => ctx.db.claim_content(key, &peer, id, mode).await?,
        None => match ctx.db.claim_content(key, &peer, id, mode).await? {
            Some(entry) => Some(entry),
            None => ctx
                .db
                .claim_scheduled(key, &peer, Some(id))
                .await?
                .map(|(_, text)| Entry::Text { text, reply: None }),
        },
    }
    .ok_or(Error::ClaimLost)?;
    ctx.events.changed(key);
    content::send(ctx, route, key, id, mode, entry).await
}

async fn dispatch(
    ctx: &Context,
    key: &str,
    route: &Route,
    id: i64,
    snapshot: &FileSnapshot,
    mode: SubmissionMode,
) -> Result<()> {
    let peer = route.peer()?;
    ctx.authorize(key, &peer)?;
    let inspected = tokio::select! {
        _ = ctx.cancelled() => return Err(Error::Reconnecting),
        result = CheckedOffer::inspect(&snapshot.path) => result,
    };
    let checked = match inspected {
        Ok(file) if file.snapshot() == snapshot => file,
        _ => {
            ctx.db.source_changed(id).await?;
            return Err(Error::Invalid("原文件已变更或无法读取，请重新选择"));
        }
    };
    let uid = checked.uid();
    let peer = route.peer()?;
    ctx.authorize(key, &peer)?;
    if !available(&peer, snapshot.items.is_some())
        || !ctx.db.claim_attachment(key, &peer, id, &uid, mode).await?
    {
        return Err(Error::Invalid("连接已变化、任务已过期或已被处理"));
    }
    if route.peer().is_err() || ctx.authorize(key, &peer).is_err() {
        if mode == SubmissionMode::Manual {
            ctx.db
                .attachment_rejected(&uid, AttachmentFailure::Rejected)
                .await?;
        } else {
            ctx.db.release_unsubmitted_attachment(&uid).await?;
        }
        return Err(Error::Reconnecting);
    }
    if let Err(e) = checked.submit(&ctx.handle, &peer).await {
        let failure = match e {
            // Refused before any offer went out: like a text, an automatic
            // send waits for the peer again.
            utalk_core::Error::Offline | utalk_core::Error::Identity
                if mode == SubmissionMode::Automatic =>
            {
                ctx.db.release_unsubmitted_attachment(&uid).await?;
                return Err(e.into());
            }
            utalk_core::Error::Closed => AttachmentFailure::Unknown,
            _ => AttachmentFailure::Rejected,
        };
        ctx.db.attachment_rejected(&uid, failure).await?;
        return Err(e.into());
    }
    Ok(())
}
