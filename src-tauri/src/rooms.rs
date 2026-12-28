use crate::error::{CommandError, CommandResult};
use crate::{Connection, node, outbox, security::Vault};
use tauri::{AppHandle, Manager, State};
use utalk_core::{
    Peer,
    rooms::{Edit, Seat},
};
pub(crate) use utalk_service::compose::RoomTarget as Target;
use utalk_service::{
    attachments::{Broadcast, Destination, Dispatch, ForwardPlan, ForwardReport, Report},
    outgoing::{Audience, Content},
    recall,
};
use utalk_storage::History;

pub(crate) const BOT: &str = "00000000000000000000000000000001";
#[tauri::command]
pub async fn room_list(db: State<'_, History>) -> CommandResult<Vec<Seat>> {
    Ok(db
        .book()
        .await
        .map_err(CommandError::from)?
        .seats
        .into_values()
        .collect())
}

#[tauri::command]
pub async fn edit_room(state: State<'_, Connection>, edit: Edit) -> CommandResult<()> {
    node(&state)
        .await?
        .edit_room(edit)
        .await
        .map_err(CommandError::from)
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn post_room(
    state: State<'_, Connection>,
    db: State<'_, History>,
    room: Target,
    text: String,
    reply: Option<i64>,
    mentions: Vec<String>,
    source: Option<crate::chat::ForwardSource>,
    automatic: Option<bool>,
) -> CommandResult<()> {
    let forwarded = source.is_some();
    if let Some(source) = source {
        source.check(&db).await.map_err(CommandError::from)?;
    }
    let post = room
        .compose(&db, text, reply, mentions)
        .await
        .map_err(CommandError::from)?;
    let h = node(&state).await?;
    if forwarded {
        Audience::All
            .publish(&h, post, Content::Text)
            .await
            .map_err(CommandError::from)
    } else {
        h.post_room_text(post, automatic.unwrap_or(false))
            .await
            .map_err(CommandError::from)
    }
}

#[tauri::command]
pub async fn recall_message(
    handoffs: State<'_, utalk_service::Handoffs>,
    state: State<'_, Connection>,
    db: State<'_, History>,
    key: String,
    id: i64,
) -> CommandResult<()> {
    let h = node(&state).await?;
    recall::recall(&handoffs, &db, &h, &key, id)
        .await
        .map_err(CommandError::from)
}

#[derive(serde::Deserialize)]
pub(crate) struct BatchOptions {
    pub routes: Vec<Option<Destination>>,
    pub pictures: Vec<String>,
}

#[tauri::command]
pub(crate) async fn send_batch(
    app: AppHandle,
    db: State<'_, History>,
    state: State<'_, Connection>,
    peers: Vec<Peer>,
    text: String,
    tokens: Vec<String>,
    options: BatchOptions,
) -> CommandResult<Vec<Report>> {
    let BatchOptions { routes, pictures } = options;
    if routes.len() != peers.len() {
        return Err(CommandError::conflict("收件人已变化，请重新选择"));
    }
    let batch = Broadcast::new(peers, text, !tokens.is_empty()).map_err(CommandError::from)?;
    let (handle, files) = {
        let mut slot = state.lock().await;
        let handle = slot.session.as_ref().map(|s| s.node().clone());
        let files = if tokens.is_empty() {
            vec![]
        } else {
            crate::selection::take_selected(&mut slot.picked, &tokens)?
        };
        (handle, files)
    };
    let images: Vec<_> = tokens.iter().map(|t| pictures.contains(t)).collect();
    for (file, image) in files.iter().zip(&images) {
        if *image && let Err(e) = file.picture_path().await {
            crate::selection::remember(&mut state.lock().await.picked, &files);
            return Err(e);
        }
    }
    let batch = batch.with_pictures(images);
    let sources: Vec<_> = files.iter().map(crate::selection::Picked::source).collect();
    let vault = app.state::<Vault>();
    let handoffs = app.state::<utalk_service::Handoffs>();
    let dispatch = Dispatch {
        db: &db,
        handoffs: &handoffs,
        handle: handle.as_ref(),
        authorize: &|key, peer| authorize(&vault, key, peer),
    };
    let reports = batch.deliver(&dispatch, &sources, &routes).await;
    for (target, report) in routes.iter().zip(&reports) {
        if let Some(target) = target
            && report.queued > 0
        {
            outbox::queue_changed(&app, &target.key).await;
        }
    }
    Ok(reports)
}

fn authorize(vault: &Vault, key: &str, peer: &Peer) -> utalk_service::Result<()> {
    utalk_service::outbox::check_recipient(&vault.policy(), &vault.bot.fingerprint(), key, peer)
}

#[tauri::command]
pub async fn forward_direct(
    app: AppHandle,
    db: State<'_, History>,
    state: State<'_, Connection>,
    plan: ForwardPlan,
) -> CommandResult<ForwardReport> {
    let handle = state
        .lock()
        .await
        .session
        .as_ref()
        .map(|s| s.node().clone());
    let vault = app.state::<Vault>();
    let handoffs = app.state::<utalk_service::Handoffs>();
    let dispatch = Dispatch {
        db: &db,
        handoffs: &handoffs,
        handle: handle.as_ref(),
        authorize: &|key, peer| authorize(&vault, key, peer),
    };
    let result = plan.deliver(&dispatch).await.map_err(CommandError::from)?;
    if result.queued {
        outbox::queue_changed(&app, &plan.target.key).await;
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use tokio::{
        net::UdpSocket,
        sync::mpsc,
        time::{Duration, timeout},
    };
    use utalk_core::rooms;
    use utalk_core::{Config, Event, start_with_files};
    use utalk_service::attachments::Broadcast;
    #[tokio::test]
    async fn mixed_batch_keeps_each_recipient_private_and_continues_after_encoding_errors() {
        timeout(Duration::from_secs(6), async {
            let (tx, mut rx) = mpsc::unbounded_channel();
            let node = start_with_files(Config::local("群发端".into()), move |e| {
                let _ = tx.send(e);
            })
            .await
            .unwrap();
            let old = UdpSocket::bind("127.0.0.1:0").await.unwrap();
            old.send_to(b"1@shiyeline:15:old:pc:3:legacy\0g\0", node.addr())
                .await
                .unwrap();
            let (tx, mut inbox) = mpsc::unbounded_channel();
            let mut cfg = Config::local("新端".into());
            cfg.targets.push(node.addr());
            let other = rooms::start(
                cfg,
                rooms::Book {
                    me: rooms::new_id(),
                    ..Default::default()
                },
                move |e| {
                    let _ = tx.send(e);
                },
            )
            .await
            .unwrap();
            other.discover().await.unwrap();
            let mut peers = vec![];
            while peers.len() < 2 {
                if let Event::Online { peer } = rx.recv().await.unwrap() {
                    peers.push(peer);
                }
            }
            peers.sort_by_key(|p| p.node.is_some());
            let dir = tempfile::tempdir().unwrap();
            let db = utalk_storage::History::open(&dir.path().join("batch.db"))
                .await
                .unwrap();
            let path = dir.path().join("report.txt");
            std::fs::write(&path, b"test").unwrap();
            let files = crate::selection::inspect(vec![path]).await.unwrap();
            let sources: Vec<_> = files.iter().map(crate::selection::Picked::source).collect();
            let reports = Broadcast::new(peers.clone(), "notice".into(), true)
                .unwrap()
                .submit(&db, &Default::default(), &node, &sources)
                .await;
            assert!(
                reports
                    .iter()
                    .all(|r| r.submitted.len() == 2 && r.failures.is_empty())
            );
            // Match the exact emitted operations, independently of filename and text.
            // Recipients are dispatched concurrently: only per-recipient order is fixed.
            let total: usize = reports.iter().map(|r| r.submitted.len()).sum();
            let mut seen: std::collections::HashMap<_, Vec<String>> = Default::default();
            for _ in 0..total {
                let (addr, uid) = loop {
                    match rx.recv().await.unwrap() {
                        Event::Outgoing {
                            addr,
                            batch_item: Some(uid),
                            ..
                        } => break (addr, uid),
                        Event::Transfer { item } => break (item.addr, item.uid),
                        _ => {}
                    }
                };
                seen.entry(addr).or_default().push(uid);
            }
            for (peer, report) in peers.iter().zip(&reports) {
                assert_eq!(seen.get(&peer.addr), Some(&report.submitted));
            }
            let mut buf = [0; 8192];
            let n = old.recv(&mut buf).await.unwrap();
            assert!(buf[..n].ends_with(b":notice\0"));
            assert_eq!(buf[..n].iter().filter(|b| **b == 0).count(), 1);
            let n = old.recv(&mut buf).await.unwrap();
            let offer = String::from_utf8_lossy(&buf[..n]);
            assert!(
                offer.contains(":report.txt:")
                    && !offer.contains("UT8:")
                    && !offer.contains(&other.addr().to_string())
            );
            let reports = Broadcast::new(peers, "🙂".into(), false)
                .unwrap()
                .submit(&db, &Default::default(), &node, &[])
                .await;
            assert_eq!(reports[0].failures.len(), 1);
            assert!(reports[0].submitted.is_empty());
            assert_eq!(reports[1].submitted.len(), 1);
            let mut received = vec![];
            let mut offered = false;
            while received.len() < 2 || !offered {
                match inbox.recv().await.unwrap() {
                    Event::Incoming { text, .. } => received.push(text),
                    Event::Transfer { item } => offered = item.file.name == "report.txt",
                    _ => {}
                }
            }
            assert_eq!(received, ["notice", "🙂"]);
            node.stop().await.unwrap();
            other.stop().await.unwrap();
        })
        .await
        .unwrap()
    }
}
