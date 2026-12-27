use super::*;
use crate::dialogs::{Picker, pick};
use crate::security::Vault;
use utalk_core::{CheckedOffer, FileSnapshot, Peer};
use utalk_storage::{
    journal::ECHO_KEY,
    outbox::{Queued, Schedule},
};
use uuid::Uuid;

#[derive(Default)]
pub(crate) struct Choices(Mutex<Vec<(String, FileSnapshot)>>);

#[derive(serde::Serialize)]
pub(crate) struct Preview {
    token: String,
    name: String,
    size: u64,
    items: Option<usize>,
}

// This picker works even if the local network is disconnected. Its private pool
// cannot supply paths to online send/preview commands or survive a restart.
#[tauri::command]
pub(crate) async fn pick_pending(
    window: tauri::Window,
    pool: State<'_, Choices>,
    folder: bool,
) -> Result<Vec<Preview>, String> {
    let paths = pick(
        &window,
        if folder {
            Picker::Folder
        } else {
            Picker::Files
        },
    )
    .await?;
    let files = prepare_choices(paths).await?;
    let mut choices = pool.0.lock().await;
    let mut previews = vec![];
    for entry in files {
        let token = Uuid::new_v4().to_string();
        previews.push(Preview {
            token: token.clone(),
            name: entry
                .path
                .file_name()
                .unwrap()
                .to_string_lossy()
                .into_owned(),
            size: entry.size,
            items: entry.items,
        });
        choices.push((token, entry));
    }
    let excess = choices.len().saturating_sub(128);
    choices.drain(..excess);
    Ok(previews)
}

async fn prepare_choices(paths: Vec<std::path::PathBuf>) -> Result<Vec<FileSnapshot>, String> {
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
#[tauri::command]
pub(crate) async fn enqueue_files(
    app: AppHandle,
    pool: State<'_, Choices>,
    db: State<'_, History>,
    key: String,
    peer: Peer,
    tokens: Vec<String>,
    schedule: Schedule,
) -> Result<(), String> {
    if tokens.is_empty() || tokens.len() > 32 {
        return Err("每批请选择 1 到 32 项".into());
    }
    check_recipient(&app.state::<Vault>(), &key, &peer)?;
    let mut choices = pool.0.lock().await;
    let files = selected(&choices, &tokens)?;
    let ids = db
        .schedule_files(&key, &peer, &files, schedule)
        .await
        .map_err(|e| e.to_string())?;
    choices.retain(|(t, _)| !tokens.contains(t));
    drop(choices);
    let _ = app.emit("utalk-outbox", &key);
    // The peer can come online while the picker or the transaction is open.
    // Only reconsider this batch, never older interrupted or manual offers.
    if !schedule.manual
        && let Some(live) = app.state::<mcp::Bridge>().online_peer(&key)
        && check_recipient(&app.state::<Vault>(), &key, &live).is_ok()
        && let Ok(handle) = node(&app.state::<Connection>()).await
    {
        let batch = ids
            .into_iter()
            .zip(files)
            .filter(|(_, snapshot)| available(&live, snapshot.items.is_some()))
            .collect();
        let notify = app.clone();
        dispatch_files(&db, &handle, &key, &live, batch, move |key| {
            let _ = notify.emit("utalk-outbox", key);
        });
    }
    Ok(())
}

fn selected(
    choices: &[(String, FileSnapshot)],
    tokens: &[String],
) -> Result<Vec<FileSnapshot>, String> {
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
#[tauri::command]
pub(crate) async fn queued_thread_keys(db: State<'_, History>) -> Result<Vec<String>, String> {
    db.queued_thread_keys().await.map_err(|e| e.to_string())
}

#[tauri::command]
pub(crate) async fn queued_files(db: State<'_, History>) -> Result<Vec<Queued>, String> {
    db.queued_files().await.map_err(|e| e.to_string())
}

#[tauri::command]
pub(crate) async fn queued_texts(
    db: State<'_, History>,
    key: String,
) -> Result<Vec<Queued>, String> {
    db.queued_texts(&key).await.map_err(|e| e.to_string())
}
#[tauri::command]
pub(crate) async fn enqueue_text(
    app: AppHandle,
    db: State<'_, History>,
    key: String,
    peer: Peer,
    text: String,
    schedule: Option<Schedule>,
) -> Result<(), String> {
    check_recipient(&app.state::<Vault>(), &key, &peer)?;
    let schedule = schedule.unwrap_or_default();
    db.schedule_text(&key, &peer, &text, schedule)
        .await
        .map_err(|e| e.to_string())?;
    let _ = app.emit("utalk-outbox", &key);
    // A presence event can win the race with SQLite. Read the live route
    // *after* the insert, never send to the stale address from the editor.
    if !schedule.manual
        && let Some(live) = app.state::<mcp::Bridge>().online_peer(&key)
        && let Ok(handle) = node(&app.state::<Connection>()).await
    {
        flush(&app, &handle, &key, &live).await;
    }
    Ok(())
}
#[tauri::command]
pub(crate) async fn cancel_queued(
    app: AppHandle,
    db: State<'_, History>,
    key: String,
    id: i64,
) -> Result<(), String> {
    db.cancel_text(&key, id)
        .await
        .map_err(|_| "这条消息已开始发送或已被移除".to_string())?;
    let _ = app.emit("utalk-outbox", key);
    Ok(())
}

#[tauri::command]
pub(crate) async fn cancel_pending_texts(
    app: AppHandle,
    db: State<'_, History>,
    key: String,
    ids: Vec<i64>,
) -> Result<u64, String> {
    let count = db
        .cancel_pending_texts(&key, &ids)
        .await
        .map_err(|e| e.to_string())?;
    let _ = app.emit("utalk-outbox", key);
    Ok(count)
}

#[tauri::command]
pub(crate) async fn submit_queued(
    app: AppHandle,
    state: State<'_, Connection>,
    db: State<'_, History>,
    key: String,
    peer: Peer,
    id: i64,
) -> Result<(), String> {
    let handle = node(&state).await?;
    check_recipient(&app.state::<Vault>(), &key, &peer)?;
    if key != ECHO_KEY
        && let Some((_, snapshot)) = db
            .pending_files(&key, &peer, Some(id))
            .await
            .map_err(|e| e.to_string())?
            .pop()
    {
        let result = dispatch(&db, &handle, &key, &peer, id, &snapshot, true).await;
        let _ = app.emit("utalk-outbox", &key);
        return result;
    }
    let (_, body) = db
        .claim_scheduled(&key, &peer, Some(id))
        .await
        .map_err(|e| e.to_string())?
        .ok_or("消息已过期、已提交或设备不匹配")?;
    let result = handle.text_for(&peer, body, None).await;
    db.finish_queued(id, result.is_ok())
        .await
        .map_err(|e| e.to_string())?;
    let _ = app.emit("utalk-outbox", key);
    result.map_err(|e| e.to_string())
}

fn check_recipient(vault: &Vault, key: &str, peer: &Peer) -> Result<(), String> {
    let policy = vault.policy();
    if peer.changed || policy.blocked(peer) || policy.changed(peer) {
        return Err("对方已被屏蔽或设备身份已变化，请重新核对".into());
    }
    if key == ECHO_KEY
        && (!peer.addr.ip().is_loopback()
            || peer.fingerprint.as_ref() != Some(&vault.bot.fingerprint()))
    {
        return Err("回声助手身份不匹配，请重新开启本机测试".into());
    }
    Ok(())
}

pub(super) async fn flush(app: &AppHandle, handle: &Handle, key: &str, peer: &Peer) {
    drain_text(
        &app.state::<History>(),
        &app.state::<Vault>(),
        handle,
        key,
        peer,
        || {
            let _ = app.emit("utalk-outbox", key);
        },
    )
    .await;
}

// Serialize the post-commit check with the journal's presence event. Independent
// SQLite claims already prevent duplicates; serialization preserves send order.
async fn drain_text(
    db: &History,
    vault: &Vault,
    handle: &Handle,
    key: &str,
    peer: &Peer,
    notify: impl Fn(),
) {
    static DRAIN: Mutex<()> = Mutex::const_new(());
    if !peer.native_chat && peer.fingerprint.is_none() {
        return;
    }
    let _guard = DRAIN.lock().await;
    for _ in 0..32 {
        if handle.needs_rebind() || check_recipient(vault, key, peer).is_err() {
            break;
        }
        let Ok(Some((id, body))) = db.claim_text(key, peer).await else {
            break;
        };
        let result = handle.text_for(peer, body, None).await;
        let recorded = match result {
            // The engine rejected this stale route before sending a packet.
            Err(utalk_core::Error::Offline | utalk_core::Error::Identity) => {
                db.release_unsubmitted_text(id).await
            }
            _ => db.finish_queued(id, result.is_ok()).await,
        };
        notify();
        if recorded.is_err() || result.is_err() {
            break;
        }
    }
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

async fn dispatch(
    db: &History,
    handle: &Handle,
    key: &str,
    peer: &Peer,
    id: i64,
    snapshot: &FileSnapshot,
    manual: bool,
) -> Result<(), String> {
    if handle.needs_rebind() {
        return Err("连接正在恢复".into());
    }
    let checked = match CheckedOffer::inspect(&snapshot.path).await {
        Ok(file) if file.snapshot() == snapshot => file,
        _ => {
            db.source_changed(id).await.map_err(|e| e.to_string())?;
            return Err("原文件已变更或无法读取，请重新选择".into());
        }
    };
    let uid = checked.uid();
    if handle.needs_rebind()
        || !db
            .claim_attachment(key, peer, id, &uid, manual)
            .await
            .map_err(|e| e.to_string())?
    {
        return Err("连接已变化、任务已过期或已被处理".into());
    }
    if let Err(e) = checked.submit(handle, peer).await {
        db.attachment_rejected(&uid, matches!(e, utalk_core::Error::Closed))
            .await
            .map_err(|e| e.to_string())?;
        return Err(e.to_string());
    }
    Ok(())
}

// Coalesce presence refreshes. A fresh profile or a periodic broadcast is
// not a new connection. Only dispatch for capabilities that just became usable.
#[derive(Default)]
pub(super) struct Ready {
    routes: std::collections::HashMap<String, (SocketAddrV4, bool, bool)>,
}
impl Ready {
    pub(super) fn offline(&mut self, key: &str) {
        self.routes.remove(key);
    }
    pub(super) async fn online(
        &mut self,
        db: &History,
        handle: &Handle,
        key: &str,
        p: &Peer,
        notify: impl Fn(&str) + Send + 'static,
    ) {
        if key == "local:echo" {
            return;
        }
        let (file, folder) = (available(p, false), available(p, true));
        if !file && !folder {
            self.offline(key);
            return;
        }
        let prior = self
            .routes
            .insert(key.into(), (p.addr, file, folder))
            .filter(|r| r.0 == p.addr);
        let file = file && !prior.is_some_and(|r| r.1);
        let folder = folder && !prior.is_some_and(|r| r.2);
        if !file && !folder {
            return;
        }
        let Ok(mut files) = db.pending_files(key, p, None).await else {
            return;
        };
        files.retain(|(_, f)| if f.items.is_some() { folder } else { file });
        dispatch_files(db, handle, key, p, files, notify);
    }
}

fn dispatch_files(
    db: &History,
    handle: &Handle,
    key: &str,
    p: &Peer,
    files: Vec<(i64, FileSnapshot)>,
    notify: impl Fn(&str) + Send + 'static,
) {
    static DISK: Mutex<()> = Mutex::const_new(());
    if files.is_empty() {
        return;
    }
    let (db, handle, key, p) = (db.clone(), handle.clone(), key.to_owned(), p.clone());
    // Never block recording receipts, transfer completion or the next
    // session on disk I/O. The engine checks the live recipient again.
    tauri::async_runtime::spawn(async move {
        let _guard = DISK.lock().await;
        for (id, snapshot) in files {
            if handle.needs_rebind() {
                break;
            }
            if !db
                .pending_files(&key, &p, None)
                .await
                .is_ok_and(|v| v.iter().any(|(i, _)| *i == id))
            {
                continue;
            }
            let _ = dispatch(&db, &handle, &key, &p, id, &snapshot, false).await;
            notify(&key);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, time::Duration};
    use utalk_storage::journal::peer_key;
    type Events = mpsc::UnboundedReceiver<Event>;
    async fn launch(cfg: Config, id: Identity) -> (Handle, Events) {
        let (tx, rx) = mpsc::unbounded_channel();
        let book = Book {
            me: room_core::new_id(),
            ..Default::default()
        };
        let h = secure::start(cfg, book, id, Policy::default(), move |e| {
            let _ = tx.send(e);
        })
        .await
        .unwrap();
        (h, rx)
    }
    async fn connect(b: &Handle) -> (Handle, Events, Peer) {
        let mut cfg = Config::local("发件人".into());
        cfg.targets.push(b.addr());
        let (a, mut rx) = launch(cfg, Identity::generate().unwrap()).await;
        a.discover().await.unwrap();
        loop {
            if let Event::Online { peer } = rx.recv().await.unwrap() {
                return (a, rx, peer);
            }
        }
    }
    #[tokio::test]
    async fn presence_and_post_commit_flush_send_once_to_the_original_echo_identity() {
        tokio::time::timeout(Duration::from_secs(12), async {
            let tmp = tempfile::tempdir().unwrap();
            let db = History::open(&tmp.path().join("text.db")).await.unwrap();
            let vault = Vault::open(tmp.path()).unwrap();
            let (receiver, mut incoming) =
                launch(Config::local("回声助手".into()), vault.bot.clone()).await;
            let (handle, mut outgoing, peer) = connect(&receiver).await;
            let mut wrong = peer.clone();
            wrong.fingerprint = Some("0".repeat(64));
            assert!(check_recipient(&vault, ECHO_KEY, &wrong).is_err());
            wrong = peer.clone();
            wrong.addr = "192.0.2.5:2425".parse().unwrap();
            assert!(check_recipient(&vault, ECHO_KEY, &wrong).is_err());
            let mut stale = peer.clone();
            stale
                .addr
                .set_port(if peer.addr.port() == 1 { 2 } else { 1 });
            for body in ["first", "second"] {
                db.enqueue_text(ECHO_KEY, &stale, body).await.unwrap();
            }
            let manual = Schedule {
                manual: true,
                ..Default::default()
            };
            db.schedule_text(ECHO_KEY, &stale, "manual", manual)
                .await
                .unwrap();
            db.queue_mcp_text(ECHO_KEY, &stale, "MCP", &"e".repeat(32), 300)
                .await
                .unwrap();
            drain_text(&db, &vault, &handle, ECHO_KEY, &stale, || {}).await;
            assert_eq!(db.queued_texts(ECHO_KEY).await.unwrap()[0].state, "waiting");
            tokio::join!(
                drain_text(&db, &vault, &handle, ECHO_KEY, &peer, || {}),
                drain_text(&db, &vault, &handle, ECHO_KEY, &peer, || {})
            );
            let rows = db.queued_texts(ECHO_KEY).await.unwrap();
            assert_eq!(rows.len(), 2);
            assert_eq!(rows[0].state, "manual");
            assert!(rows[1].mcp);
            let mut sent = vec![];
            while let Ok(e) = outgoing.try_recv() {
                if let Event::Outgoing { text, .. } = e {
                    sent.push(text);
                }
            }
            assert_eq!(sent, ["first", "second"]);
            let mut received = vec![];
            while received.len() < 2 {
                if let Event::Incoming { text, .. } = incoming.recv().await.unwrap() {
                    received.push(text);
                }
            }
            received.sort();
            assert_eq!(received, ["first", "second"]);
            handle.stop().await.unwrap();
            receiver.stop().await.unwrap();
        })
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn post_commit_offers_only_the_new_batch_once() {
        tokio::time::timeout(Duration::from_secs(12), async {
            let tmp = tempfile::tempdir().unwrap();
            let file = tmp.path().join("pending.bin");
            fs::write(&file, b"synthetic").unwrap();
            let db = History::open(&tmp.path().join("files.db")).await.unwrap();
            let files = prepare_choices(vec![file]).await.unwrap();
            let (receiver, _incoming) = launch(
                Config::local("收件人".into()),
                Identity::generate().unwrap(),
            )
            .await;
            let (handle, _outgoing, peer) = connect(&receiver).await;
            let key = peer_key(&peer).unwrap();
            for manual in [false, true] {
                db.schedule_files(
                    &key,
                    &peer,
                    &files,
                    Schedule {
                        manual,
                        ..Default::default()
                    },
                )
                .await
                .unwrap();
            }
            let ids = db
                .schedule_files(&key, &peer, &files, Schedule::default())
                .await
                .unwrap();
            let batch: Vec<_> = ids.into_iter().zip(files).collect();
            let (tx, mut rx) = mpsc::unbounded_channel();
            for files in [batch.clone(), batch] {
                let tx = tx.clone();
                dispatch_files(&db, &handle, &key, &peer, files, move |_| {
                    let _ = tx.send(());
                });
            }
            drop(tx);
            assert_eq!(rx.recv().await, Some(()));
            assert_eq!(rx.recv().await, None);
            let rows = db.queued_texts(&key).await.unwrap();
            assert_eq!(
                rows.iter()
                    .map(|row| row.state.as_str())
                    .collect::<Vec<_>>(),
                ["waiting", "manual", "sending"]
            );
            handle.stop().await.unwrap();
            receiver.stop().await.unwrap();
        })
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn deferred_attachments_resume_after_rebind_without_replaying_a_manual_or_changed_source()
    {
        tokio::time::timeout(Duration::from_secs(20), round_trip())
            .await
            .unwrap();
    }
    async fn round_trip() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("history.db");
        let file = tmp.path().join("task.bin");
        let dir = tmp.path().join("tree");
        let bad = tmp.path().join("changed.txt");
        let saved = tmp.path().join("received");
        fs::create_dir(&dir).unwrap();
        fs::create_dir(&saved).unwrap();
        fs::write(&file, vec![3; 32768]).unwrap();
        fs::write(dir.join("nested"), b"folder").unwrap();
        fs::write(&bad, b"old").unwrap();
        let selection = prepare_choices(vec![file.clone(), dir, bad.clone()])
            .await
            .unwrap();
        let choices = vec![("token".to_string(), selection[0].clone())];
        assert!(selected(&choices, &["token".into(), "token".into()]).is_err());
        assert!(selected(&choices, &["/not-a-token".into()]).is_err());
        let (b, mut incoming) = launch(
            Config::local("收件人".into()),
            Identity::generate().unwrap(),
        )
        .await;
        let (first, _, p) = connect(&b).await;
        let key = peer_key(&p).unwrap();
        first.stop().await.unwrap();
        let db = History::open(&path).await.unwrap();
        db.schedule_files(&key, &p, &selection, Schedule::default())
            .await
            .unwrap();
        db.schedule_files(
            &key,
            &p,
            &selection[..1],
            Schedule {
                manual: true,
                ..Default::default()
            },
        )
        .await
        .unwrap();
        db.close().await;
        fs::write(&bad, b"new").unwrap();
        let db = History::open(&path).await.unwrap();
        for round in 0..2 {
            let (a, mut events, peer) = connect(&b).await;
            let mut journal = Journal::new(db.clone(), None);
            journal
                .push(Event::Online { peer: peer.clone() })
                .await
                .unwrap();
            let mut ready = Ready::default();
            let (tx, mut rx) = mpsc::unbounded_channel();
            ready
                .online(&db, &a, &key, &peer, move |_| {
                    let _ = tx.send(());
                })
                .await;
            ready
                .online(&db, &a, &key, &peer, |_| panic!("duplicate presence"))
                .await;
            for _ in 0..if round == 0 { 3 } else { 2 } {
                rx.recv().await.unwrap();
            }
            let mut waiting = 0;
            let mut finished = 0;
            while finished < 2 {
                tokio::select! {
                    e=events.recv()=>{
                        let e=e.unwrap();
                        if let Event::Transfer{item}=&e{
                            if item.stage==Stage::Waiting {
                                waiting+=1;
                                if waiting==2 && round==0 {a.stop().await.unwrap();}
                            }
                            if matches!(item.stage,Stage::Completed|Stage::Cancelled){
                                assert_eq!(item.interrupted,round==0);
                                finished+=1;
                            }
                        }
                        journal.push(e).await.unwrap();
                    }
                    e=incoming.recv(),if round==1=>{
                        if let Event::Transfer{item}=e.unwrap() && item.stage==Stage::Waiting && item.addr==a.addr() {
                            b.accept(item.uid,saved.clone()).await.unwrap();
                        }
                    }
                }
            }
            if round == 1 {
                a.stop().await.unwrap();
            }
            journal.finish().await.unwrap();
            let remaining = db.outbox_rows(None).await.unwrap();
            assert_eq!(remaining.len(), if round == 0 { 4 } else { 2 });
            assert_eq!(remaining.last().unwrap().state, "manual");
            assert_eq!(remaining[remaining.len() - 2].state, "changed");
        }
        while !saved.join("tree/nested").exists() || !saved.join("task.bin").exists() {
            tokio::time::sleep(Duration::from_millis(15)).await;
        }
        assert_eq!(fs::read(saved.join("tree/nested")).unwrap(), b"folder");
        assert_eq!(
            fs::read(saved.join("task.bin")).unwrap(),
            fs::read(file).unwrap()
        );
        b.stop().await.unwrap();
    }
}
