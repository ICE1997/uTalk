//! Desktop-authored deferred items. MCP owns its own authorization and claims.
use crate::{delivery::Context, queue::Queue, routing::DirectText};
use std::{
    collections::{HashMap, HashSet},
    sync::{Arc, Mutex},
};
use tokio::sync::oneshot;
use utalk_core::{CheckedOffer, FileSnapshot, Peer, secure::Policy};
use utalk_storage::journal::{ECHO_KEY, peer_key};

pub async fn prepare_choices(paths: Vec<std::path::PathBuf>) -> Result<Vec<FileSnapshot>, String> {
    if paths.len() > 32 {
        return Err("每批最多选择 32 项".into());
    }
    let mut files = Vec::new();
    for path in paths {
        let checked = CheckedOffer::inspect(&path)
            .await
            .map_err(|e| format!("无法校验选择的项目。{e}"))?;
        files.push(checked.snapshot().clone());
    }
    Ok(files)
}

pub fn selected(
    choices: &[(String, FileSnapshot)],
    tokens: &[String],
) -> Result<Vec<FileSnapshot>, String> {
    if tokens.is_empty() || tokens.len() > 32 {
        return Err("每批请选择 1 到 32 项".into());
    }
    let mut files = vec![];
    let mut entries = 0;
    for (i, token) in tokens.iter().enumerate() {
        let (_, f) = choices
            .iter()
            .find(|(t, _)| t == token && !tokens[..i].contains(t))
            .ok_or("选择已失效，请重新添加文件")?;
        entries += f.items.unwrap_or_default();
        if entries > 10000 {
            return Err("每批文件夹合计最多 10000 项".into());
        }
        files.push(f.clone())
    }
    Ok(files)
}

pub fn check_recipient(policy: &Policy, bot: &str, key: &str, peer: &Peer) -> Result<(), String> {
    if peer.changed || policy.blocked(peer) || policy.changed(peer) {
        return Err("对方已被屏蔽或设备身份已变化，请重新核对".into());
    }
    if key != ECHO_KEY && !peer_key(peer).is_ok_and(|live| live == key) {
        return Err("会话与设备身份不匹配".into());
    }
    if key == ECHO_KEY
        && (!peer.addr.ip().is_loopback() || peer.fingerprint.as_deref() != Some(bot))
    {
        return Err("回声助手身份不匹配，请重新开启本机测试".into());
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
    fn peer(&self) -> Result<Peer, String> {
        self.live
            .lock()
            .unwrap()
            .clone()
            .ok_or_else(|| "对方已离线".into())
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
    manual: Vec<(i64, oneshot::Sender<Result<(), String>>)>,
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
    ) -> Result<oneshot::Receiver<Result<(), String>>, String> {
        let route = self.0.get(key).ok_or("对方已离线")?;
        if !same_recipient(&route.peer()?, expected) {
            return Err("原设备身份或地址已变化".into());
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
        let _ = dispatch(&ctx, &key, route, id, &snapshot, false).await;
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
            _ => ctx.db.finish_queued(id, result.is_ok()).await,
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

fn error(e: impl std::fmt::Display) -> String {
    e.to_string()
}

async fn submit(ctx: &Context, route: &Route, key: &str, id: i64) -> Result<(), String> {
    let peer = route.peer()?;
    ctx.authorize(key, &peer)?;
    if key != ECHO_KEY
        && let Some((_, snapshot)) = ctx
            .db
            .pending_files(key, &peer, Some(id))
            .await
            .map_err(error)?
            .pop()
    {
        return dispatch(ctx, key, route, id, &snapshot, true).await;
    }
    let (_, body) = ctx
        .db
        .claim_scheduled(key, &peer, Some(id))
        .await
        .map_err(error)?
        .ok_or("消息已过期、已提交或设备不匹配")?;
    let result = if route.peer().is_err() || ctx.authorize(key, &peer).is_err() {
        Err("对方已离线或身份已变化".into())
    } else {
        DirectText::new(&peer, body, None)
            .submit(&ctx.handle)
            .await
            .map_err(error)
    };
    ctx.db
        .finish_queued(id, result.is_ok())
        .await
        .map_err(error)?;
    result
}

async fn dispatch(
    ctx: &Context,
    key: &str,
    route: &Route,
    id: i64,
    snapshot: &FileSnapshot,
    manual: bool,
) -> Result<(), String> {
    let peer = route.peer()?;
    ctx.authorize(key, &peer)?;
    let inspected = tokio::select! {
        _=ctx.cancelled()=>return Err("连接正在恢复".into()),
        result=CheckedOffer::inspect(&snapshot.path)=>result,
    };
    let checked = match inspected {
        Ok(file) if file.snapshot() == snapshot => file,
        _ => {
            ctx.db.source_changed(id).await.map_err(error)?;
            return Err("原文件已变更或无法读取，请重新选择".into());
        }
    };
    let uid = checked.uid();
    let peer = route.peer()?;
    ctx.authorize(key, &peer)?;
    if !available(&peer, snapshot.items.is_some())
        || !ctx
            .db
            .claim_attachment(key, &peer, id, &uid, manual)
            .await
            .map_err(error)?
    {
        return Err("连接已变化、任务已过期或已被处理".into());
    }
    if route.peer().is_err() || ctx.authorize(key, &peer).is_err() {
        if manual {
            ctx.db
                .attachment_rejected(&uid, false)
                .await
                .map_err(error)?;
        } else {
            ctx.db
                .release_unsubmitted_attachment(&uid)
                .await
                .map_err(error)?;
        }
        return Err("连接正在恢复".into());
    }
    if let Err(e) = checked.submit(&ctx.handle, &peer).await {
        ctx.db
            .attachment_rejected(&uid, matches!(e, utalk_core::Error::Closed))
            .await
            .map_err(error)?;
        return Err(error(e));
    }
    Ok(())
}
