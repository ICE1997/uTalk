//! Desktop-authored deferred items. MCP owns its own authorization and claims.
use crate::{Error, Result, delivery::Context, queue::Queue, routing::DirectText};
use std::{
    collections::{HashMap, HashSet},
    sync::{Arc, Mutex},
};
use tokio::sync::oneshot;
use utalk_core::{CheckedOffer, FileSnapshot, Peer, secure::Policy};
use utalk_storage::{
    journal::{ECHO_KEY, peer_key},
    outbox::{AttachmentFailure, SubmissionMode, TextSubmission},
};

/// Serialize desktop submissions and queue dispatch for the same conversation.
/// Do not hold the connection mutex while waiting for a turn.
pub async fn sequence(key: &str) -> tokio::sync::OwnedMutexGuard<()> {
    crate::queue::Handoff::Direct(key.to_owned()).lock().await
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
    text: bool,
    files: bool,
    folders: bool,
    added: HashSet<i64>,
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
                batch.text |= text;
                batch.files |= files;
                batch.folders |= folders;
                batch
            });
        }
    }

    pub fn wake(&self, queue: &Queue<String, Batch>, key: &str, text: bool, ids: &[i64]) {
        if let Some(route) = self.0.get(key) {
            queue.push(key.to_owned(), |pending| {
                let mut batch = Batch::coalesce(route, pending);
                batch.text |= text;
                batch.added.extend(ids);
                batch
            });
        }
    }
}

impl Batch {
    fn coalesce(route: &Arc<Route>, pending: Option<Self>) -> Self {
        pending
            .filter(|prev| Arc::ptr_eq(route, &prev.route))
            .unwrap_or_else(|| Self {
                route: route.clone(),
                text: false,
                files: false,
                folders: false,
                added: HashSet::new(),
                manual: Vec::new(),
            })
    }
}

pub(crate) async fn run(ctx: Arc<Context>, key: String, batch: Batch) {
    let route = &batch.route;
    for (id, reply) in batch.manual {
        if !reply.is_closed() {
            let _ = reply.send(submit(&ctx, route, &key, id).await);
        }
    }
    if batch.text {
        drain_text(&ctx, &key, route).await;
    }
    if !batch.files && !batch.folders && batch.added.is_empty() {
        return;
    }
    let Ok(peer) = route.peer() else { return };
    if ctx.authorize(&key, &peer).is_err() {
        return;
    }
    let rows = match ctx.db.pending_files(&key, &peer, None).await {
        Ok(v) => v,
        Err(e) => return ctx.warn(e),
    };
    for (id, snapshot) in rows {
        if ctx.stopping() {
            break;
        }
        let folder = snapshot.items.is_some();
        let new_channel = if folder { batch.folders } else { batch.files };
        if !new_channel && !batch.added.contains(&id) {
            continue;
        }
        let Ok(live) = route.peer() else { break };
        if !available(&live, folder) {
            continue;
        }
        let _ = dispatch(&ctx, &key, route, id, &snapshot, SubmissionMode::Automatic).await;
        ctx.events.changed(&key);
    }
}

async fn drain_text(ctx: &Context, key: &str, route: &Route) {
    // Requeue at the back of the worker pool if more messages arrive while a
    // turn is running. A single thread can hold at most 32 pending items.
    for _ in 0..32 {
        let Ok(peer) = route.peer() else { break };
        if (!peer.native_chat && peer.fingerprint.is_none()) || ctx.authorize(key, &peer).is_err() {
            break;
        }
        let (id, body) = match ctx.db.claim_text(key, &peer).await {
            Ok(Some(msg)) => msg,
            Ok(None) => break,
            Err(e) => return ctx.warn(e),
        };
        // Shutdown or address replacement can race the SQLite transaction.
        let result = if route.peer().is_err() || ctx.authorize(key, &peer).is_err() {
            Err(utalk_core::Error::Offline)
        } else {
            DirectText::new(&peer, body, None).submit(&ctx.handle).await
        };
        let recorded = match result {
            Err(utalk_core::Error::Offline | utalk_core::Error::Identity) => {
                ctx.db.release_unsubmitted_text(id).await
            }
            Ok(_) => ctx.db.finish_queued(id, TextSubmission::Accepted).await,
            Err(_) => ctx.db.finish_queued(id, TextSubmission::Failed).await,
        };
        ctx.events.changed(key);
        if let Err(e) = recorded {
            return ctx.warn(e);
        }
        if result.is_err() {
            break;
        }
    }
}

async fn submit(ctx: &Context, route: &Route, key: &str, id: i64) -> Result<()> {
    let peer = route.peer()?;
    ctx.authorize(key, &peer)?;
    if key != ECHO_KEY
        && let Some((_, snapshot)) = ctx.db.pending_files(key, &peer, Some(id)).await?.pop()
    {
        return dispatch(ctx, key, route, id, &snapshot, SubmissionMode::Manual).await;
    }
    let (_, body) = ctx
        .db
        .claim_scheduled(key, &peer, Some(id))
        .await?
        .ok_or(Error::Invalid("消息已过期、已提交或设备不匹配"))?;
    let result = if route.peer().is_err() || ctx.authorize(key, &peer).is_err() {
        Err(Error::Invalid("对方已离线或身份已变化"))
    } else {
        DirectText::new(&peer, body, None)
            .submit(&ctx.handle)
            .await
            .map_err(Error::from)
    };
    let status = match result {
        Ok(_) => TextSubmission::Accepted,
        Err(_) => TextSubmission::Failed,
    };
    ctx.db.finish_queued(id, status).await?;
    result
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
            utalk_core::Error::Closed => AttachmentFailure::Unknown,
            _ => AttachmentFailure::Rejected,
        };
        ctx.db.attachment_rejected(&uid, failure).await?;
        return Err(e.into());
    }
    Ok(())
}
