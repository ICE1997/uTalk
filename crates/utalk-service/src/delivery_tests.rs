//! Isolated engine + SQLite tests for the same driver used by the desktop.
mod native;
use crate::{
    Delivery, Events as DeliveryEvents,
    outbox::{check_recipient, prepare_choices, selected},
};
use std::sync::atomic::{AtomicBool, Ordering};
use std::{fs, time::Duration};
use tokio::sync::mpsc;
use utalk_core::{
    Config, Event, Handle, Peer, Stage,
    rooms::{self as room_core, Book},
    secure::{self, Identity, Policy},
};
use utalk_storage::{
    History,
    journal::{ECHO_KEY, Journal, Notice, peer_key},
    outbox::Schedule,
};

pub(super) struct Local;
impl DeliveryEvents for Local {
    fn policy(&self) -> Policy {
        Policy::default()
    }
    fn notice(&self, n: Notice) {
        if let Notice::Warning { detail } = n {
            panic!("{detail}");
        }
    }
    fn changed(&self, _: &str) {}
}

// The policy changes between the initial check and the handoff after SQLite
// commits a claim. A refusal here is known to be safe to re-arm.
struct Revoked {
    allowed: AtomicBool,
    peer: Peer,
}
impl DeliveryEvents for Revoked {
    fn policy(&self) -> Policy {
        if self.allowed.swap(false, Ordering::SeqCst) {
            Policy::default()
        } else {
            Policy {
                blocked: vec![self.peer.clone()],
                ..Default::default()
            }
        }
    }
    fn notice(&self, n: Notice) {
        Local.notice(n);
    }
    fn changed(&self, _: &str) {}
}

fn online(d: &Delivery, key: &str, p: &Peer) {
    d.observe_mut(&mut Notice::Online {
        key: key.to_owned(),
        peer: p.clone(),
    });
}
type Events = mpsc::UnboundedReceiver<Event>;
pub(super) async fn launch(cfg: Config, id: Identity) -> (Handle, Events) {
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
async fn offline_and_shutdown_invalidate_buffered_wakes_without_losing_waiting_items() {
    tokio::time::timeout(Duration::from_secs(10), async {
        let tmp = tempfile::tempdir().unwrap();
        let db = History::open(&tmp.path().join("shutdown.db"))
            .await
            .unwrap();
        let (receiver, _) = launch(
            Config::local("收件人".into()),
            Identity::generate().unwrap(),
        )
        .await;
        let (handle, mut outgoing, peer) = connect(&receiver).await;
        let key = peer_key(&peer).unwrap();
        db.enqueue_text(&key, &peer, "next session").await.unwrap();
        let driver = Delivery::start(
            db.clone(),
            handle.clone(),
            String::new(),
            Default::default(),
            Default::default(),
            Local,
        );
        // The current-thread runtime cannot run a worker until the next await.
        online(&driver, &key, &peer);
        driver.observe_mut(&mut Notice::Offline {
            key: key.clone(),
            last_seen: None,
        });
        driver.text_committed(&key);
        driver.idle().await;
        assert_eq!(db.queued_texts(&key).await.unwrap()[0].state, "waiting");
        online(&driver, &key, &peer);
        driver.stop();
        driver.text_committed(&key);
        online(&driver, &key, &peer);
        driver.shutdown().await;
        assert_eq!(db.queued_texts(&key).await.unwrap()[0].state, "waiting");
        let blocked = Delivery::start(
            db.clone(),
            handle.clone(),
            String::new(),
            Default::default(),
            Default::default(),
            Revoked {
                allowed: AtomicBool::new(true),
                peer: peer.clone(),
            },
        );
        online(&blocked, &key, &peer);
        blocked.idle().await;
        blocked.shutdown().await;
        assert_eq!(db.queued_texts(&key).await.unwrap()[0].state, "waiting");
        let next = Delivery::start(
            db.clone(),
            handle.clone(),
            String::new(),
            Default::default(),
            Default::default(),
            Local,
        );
        let mut wrong = peer.clone();
        wrong.fingerprint = Some("f".repeat(64));
        online(&next, &key, &wrong);
        next.idle().await;
        assert_eq!(db.queued_texts(&key).await.unwrap()[0].state, "waiting");
        online(&next, &key, &peer);
        for _ in 0..20 {
            next.text_committed(&key);
        }
        next.idle().await;
        next.shutdown().await;
        assert!(db.queued_texts(&key).await.unwrap().is_empty());
        let mut sent = Vec::new();
        while let Ok(event) = outgoing.try_recv() {
            if let Event::Outgoing { text, .. } = event {
                sent.push(text);
            }
        }
        assert_eq!(sent, ["next session"]);
        handle.stop().await.unwrap();
        receiver.stop().await.unwrap();
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn unrelated_room_posts_do_not_wait_for_another_recall() {
    use crate::room_text::handoff;
    let handoffs = crate::Handoffs::default();
    let held = handoff(&handoffs, 1).await;
    let other = tokio::time::timeout(Duration::from_secs(1), handoff(&handoffs, 2))
        .await
        .unwrap();
    let pending = handoff(&handoffs, 1);
    tokio::pin!(pending);
    assert!(
        tokio::time::timeout(Duration::from_millis(15), &mut pending)
            .await
            .is_err()
    );
    drop(held);
    let _next = tokio::time::timeout(Duration::from_secs(1), pending)
        .await
        .unwrap();
    drop(other);
}

#[tokio::test]
async fn presence_and_post_commit_flush_send_once_to_the_original_echo_identity() {
    tokio::time::timeout(Duration::from_secs(12), async {
        let tmp = tempfile::tempdir().unwrap();
        let db = History::open(&tmp.path().join("text.db")).await.unwrap();
        let bot = Identity::generate().unwrap();
        let (receiver, mut incoming) = launch(Config::local("回声助手".into()), bot.clone()).await;
        let (handle, mut outgoing, peer) = connect(&receiver).await;
        let mut wrong = peer.clone();
        wrong.fingerprint = Some("0".repeat(64));
        assert!(check_recipient(&Policy::default(), &bot.fingerprint(), ECHO_KEY, &wrong).is_err());
        wrong = peer.clone();
        wrong.addr = "192.0.2.5:2425".parse().unwrap();
        assert!(check_recipient(&Policy::default(), &bot.fingerprint(), ECHO_KEY, &wrong).is_err());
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
        let delivery = Delivery::start(
            db.clone(),
            handle.clone(),
            bot.fingerprint(),
            Default::default(),
            Default::default(),
            Local,
        );
        online(&delivery, ECHO_KEY, &stale);
        delivery.idle().await;
        assert_eq!(db.queued_texts(ECHO_KEY).await.unwrap()[0].state, "waiting");
        online(&delivery, ECHO_KEY, &peer);
        delivery.text_committed(ECHO_KEY);
        delivery.idle().await;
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
        assert!(delivery.submit(ECHO_KEY, &stale, rows[0].id).await.is_err());
        assert!(delivery.submit(ECHO_KEY, &peer, rows[1].id).await.is_err());
        let submit = || delivery.submit(ECHO_KEY, &peer, rows[0].id);
        let (first, second) = tokio::join!(submit(), submit());
        assert_ne!(first.is_ok(), second.is_ok());
        delivery.shutdown().await;
        let left = db.queued_texts(ECHO_KEY).await.unwrap();
        assert_eq!(left.len(), 1);
        assert!(left[0].mcp);
        let mut manual_count = 0;
        while let Ok(event) = outgoing.try_recv() {
            if let Event::Outgoing { text, .. } = event {
                assert_eq!(text, "manual");
                manual_count += 1;
            }
        }
        assert_eq!(manual_count, 1);
        handle.stop().await.unwrap();
        receiver.stop().await.unwrap();
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn live_text_joins_the_backlog_but_forwarding_and_other_peers_do_not() {
    tokio::time::timeout(Duration::from_secs(12), async {
        let tmp = tempfile::tempdir().unwrap();
        let db = History::open(&tmp.path().join("order.db")).await.unwrap();
        let (receiver, _) = launch(
            Config::local("接收方".into()),
            Identity::generate().unwrap(),
        )
        .await;
        let (handle, mut events, peer) = connect(&receiver).await;
        let key = peer_key(&peer).unwrap();
        let delivery = Delivery::start(
            db.clone(),
            handle.clone(),
            String::new(),
            Default::default(),
            Default::default(),
            Local,
        );
        db.enqueue_text(&key, &peer, "离线文字").await.unwrap();
        let batch =
            crate::attachments::Broadcast::new(vec![peer.clone()], "越过队首".into(), false)
                .unwrap();
        let reports = batch.submit(&db, &Default::default(), &handle, &[]).await;
        assert!(reports[0].submitted.is_empty());
        assert_eq!(reports[0].failures.len(), 1);
        assert!(
            delivery
                .send_direct(&key, &peer, "转发".into(), None, false)
                .await
                .is_err()
        );
        delivery
            .send_direct(&key, &peer, "刚上线".into(), None, true)
            .await
            .unwrap();
        let waiting = db.queued_texts(&key).await.unwrap();
        assert_eq!(
            waiting.iter().map(|v| v.body.as_str()).collect::<Vec<_>>(),
            ["离线文字", "刚上线"]
        );
        let turn = delivery.handoffs().direct(&key).await;
        online(&delivery, &key, &peer);
        let other = delivery.handoffs().direct("another").await;
        drop(other);
        drop(turn);
        delivery.idle().await;
        delivery
            .send_direct(&key, &peer, "在线".into(), None, true)
            .await
            .unwrap();
        assert!(!db.has_pending(&key).await.unwrap());
        let mut sent = vec![];
        while sent.len() < 3 {
            if let Event::Outgoing { text, .. } = events.recv().await.unwrap() {
                sent.push(text);
            }
        }
        assert_eq!(sent, ["离线文字", "刚上线", "在线"]);
        delivery.shutdown().await;
        handle.stop().await.unwrap();
        receiver.stop().await.unwrap();
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn a_queue_merged_past_its_capacity_drains_in_one_wakeup() {
    tokio::time::timeout(Duration::from_secs(20), async {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("merged.db");
        let db = History::open(&path).await.unwrap();
        let (receiver, _) = launch(
            Config::local("接收方".into()),
            Identity::generate().unwrap(),
        )
        .await;
        let (handle, mut events, peer) = connect(&receiver).await;
        let key = peer_key(&peer).unwrap();
        for i in 0..32 {
            db.enqueue_text(&key, &peer, &format!("第{i}条")).await.unwrap();
        }
        assert!(db.enqueue_text(&key, &peer, "已满").await.is_err());
        // What a relocation merge leaves behind: the old thread's rows join.
        let raw = sqlx::SqlitePool::connect(&format!("sqlite://{}", path.display()))
            .await
            .unwrap();
        sqlx::query(
            "INSERT INTO outbox(thread,identity,expires_ms,body,state,queued_ms)
             SELECT thread,identity,expires_ms,body,state,queued_ms FROM outbox ORDER BY id LIMIT 8",
        )
        .execute(&raw)
        .await
        .unwrap();
        raw.close().await;
        let delivery = Delivery::start(
            db.clone(),
            handle.clone(),
            String::new(),
            Default::default(),
            Default::default(),
            Local,
        );
        online(&delivery, &key, &peer);
        delivery.idle().await;
        assert!(!db.has_pending(&key).await.unwrap());
        let mut sent = 0;
        while sent < 40 {
            if let Event::Outgoing { .. } = events.recv().await.unwrap() {
                sent += 1;
            }
        }
        delivery.shutdown().await;
        handle.stop().await.unwrap();
        receiver.stop().await.unwrap();
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn desktop_retry_and_broker_respect_a_folder_waiting_for_its_channel() {
    use crate::attachments::retry;
    use utalk_storage::outbox::TextSubmission;

    struct Wake(std::sync::Arc<AtomicBool>);
    impl DeliveryEvents for Wake {
        fn policy(&self) -> Policy {
            Policy::default()
        }
        fn notice(&self, n: Notice) {
            Local.notice(n)
        }
        fn changed(&self, _: &str) {}
        fn wake_mcp(&self) {
            self.0.store(true, Ordering::SeqCst);
        }
    }

    tokio::time::timeout(Duration::from_secs(10), async {
        let tmp = tempfile::tempdir().unwrap();
        let db = History::open(&tmp.path().join("mixed.db")).await.unwrap();
        let folder = tmp.path().join("folder");
        fs::create_dir(&folder).unwrap();
        let file = folder.join("retry.bin");
        fs::write(&file, b"synthetic").unwrap();
        let (receiver, _) = launch(Config::local("收件人".into()), Identity::generate().unwrap()).await;
        let (handle, mut events, mut peer) = connect(&receiver).await;
        let key = peer_key(&peer).unwrap();
        let mut journal = Journal::new(db.clone(), None);
        journal.push(Event::Online { peer:peer.clone() }).await.unwrap();
        let uid = handle.offer_for(&peer, file, false).await.unwrap();
        handle.cancel(uid.clone()).await.unwrap();
        loop {
            let event = events.recv().await.unwrap();
            let cancelled = matches!(&event, Event::Transfer { item } if item.uid == uid && item.stage == Stage::Cancelled);
            journal.push(event).await.unwrap();
            if cancelled { break; }
        }

        let signal = std::sync::Arc::new(AtomicBool::new(false));
        let delivery = Delivery::start(db.clone(), handle.clone(), String::new(), Default::default(), Default::default(), Wake(signal.clone()));
        let choices = prepare_choices(vec![folder]).await.unwrap();
        let first = db.schedule_files(&key, &peer, &choices, Schedule::default()).await.unwrap()[0];
        let send_id = "e".repeat(32);
        let mcp = db.queue_mcp_text(&key, &peer, "broker", &send_id, 900).await.unwrap();
        peer.folders = false;
        online(&delivery, &key, &peer);
        online(&delivery, &key, &peer);
        delivery.idle().await;
        assert!(!signal.load(Ordering::SeqCst));
        assert!(db.claim_mcp_text(&key, &peer, &send_id).await.unwrap().is_none());
        assert!(matches!(retry(delivery.handoffs(), &db, &handle, &key, &uid, None).await, Err(crate::Error::Invalid(_))));

        db.cancel_text(&key, first).await.unwrap();
        delivery.text_committed(&key);
        delivery.idle().await;
        assert!(signal.load(Ordering::SeqCst));
        delivery.send_direct(&key, &peer, "after".into(), None, true).await.unwrap();
        delivery.idle().await;
        assert_eq!(db.queued_texts(&key).await.unwrap().len(), 2);
        assert!(matches!(retry(delivery.handoffs(), &db, &handle, &key, &uid, None).await, Err(crate::Error::Invalid(_))));
        assert_eq!(mcp, db.claim_mcp_text(&key, &peer, &send_id).await.unwrap().unwrap().0);
        db.finish_queued(mcp, TextSubmission::Accepted).await.unwrap();
        delivery.text_committed(&key);
        delivery.text_committed(&key);
        delivery.idle().await;
        assert!(db.queued_texts(&key).await.unwrap().is_empty());
        retry(delivery.handoffs(), &db, &handle, &key, &uid, None).await.unwrap();
        let mut sent = vec![];
        loop {
            match events.recv().await.unwrap() {
                Event::Outgoing { text,.. } => sent.push(text),
                Event::Transfer { item } if item.stage==Stage::Waiting => {
                    assert_ne!(item.uid,uid);
                    break;
                }
                _=>{}
            }
        }
        assert_eq!(sent,["after"]);
        delivery.shutdown().await;
        handle.stop().await.unwrap();
        receiver.stop().await.unwrap();
    }).await.unwrap();
}

#[tokio::test]
async fn post_commit_drains_preceding_automatic_offers_once_but_skips_manual() {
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
        let delivery = Delivery::start(
            db.clone(),
            handle.clone(),
            String::new(),
            Default::default(),
            Default::default(),
            Local,
        );
        online(&delivery, &key, &peer);
        delivery.idle().await;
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
        delivery.files_committed(&key, &ids);
        delivery.files_committed(&key, &ids);
        delivery.idle().await;
        delivery.shutdown().await;
        let rows = db.queued_texts(&key).await.unwrap();
        assert_eq!(
            rows.iter()
                .map(|row| row.state.as_str())
                .collect::<Vec<_>>(),
            ["sending", "manual", "sending"]
        );
        handle.stop().await.unwrap();
        receiver.stop().await.unwrap();
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn deferred_attachments_resume_after_rebind_without_replaying_a_manual_or_changed_source() {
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
        let delivery = Delivery::start(
            db.clone(),
            a.clone(),
            String::new(),
            Default::default(),
            Default::default(),
            Local,
        );
        online(&delivery, &key, &peer);
        delivery.idle().await;
        online(&delivery, &key, &peer);
        delivery.idle().await;
        delivery.shutdown().await;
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

#[tokio::test]
async fn a_batch_sends_or_queues_a_folder_only_for_recipients_that_take_folders() {
    use crate::attachments::{Broadcast, Destination, Dispatch, Selection};
    use utalk_core::CheckedOffer;
    tokio::time::timeout(Duration::from_secs(10), async {
        let tmp = tempfile::tempdir().unwrap();
        let db = History::open(&tmp.path().join("batch-folder.db"))
            .await
            .unwrap();
        let folder = tmp.path().join("资料");
        fs::create_dir_all(folder.join("子目录")).unwrap();
        fs::write(folder.join("子目录/a.txt"), b"synthetic").unwrap();
        let (receiver, _) = launch(
            Config::local("收件人".into()),
            Identity::generate().unwrap(),
        )
        .await;
        let (handle, mut events, peer) = connect(&receiver).await;
        assert!(peer.folders && utalk_core::takes_folders(&peer));
        let checked = CheckedOffer::inspect(&folder).await.unwrap();
        let tree = checked.folder().unwrap().clone();
        let meta = fs::metadata(&folder).unwrap();
        let files = [Selection {
            path: &folder,
            folder: Some(&tree),
            size: tree.size(),
            modified: meta.modified().unwrap(),
        }];
        let handoffs = Default::default();
        let dispatch = Dispatch {
            db: &db,
            handoffs: &handoffs,
            handle: Some(&handle),
            authorize: &|_, _| Ok(()),
        };

        let mut old = peer.clone();
        old.folders = false;
        let refused = Broadcast::new(vec![old], String::new(), true).unwrap();
        let report = refused.deliver(&dispatch, &files, &[]).await;
        assert_eq!(report[0].failures, ["对方不能接收文件夹"]);

        let live = Broadcast::new(vec![peer.clone()], String::new(), true).unwrap();
        let report = live.deliver(&dispatch, &files, &[]).await;
        assert_eq!(
            (report[0].submitted.len(), report[0].failures.len()),
            (1, 0)
        );
        loop {
            if let Event::Transfer { item } = events.recv().await.unwrap()
                && item.uid == report[0].submitted[0]
            {
                assert!(item.folder);
                break;
            }
        }

        let key = peer_key(&peer).unwrap();
        let queued = Broadcast::new(vec![peer.clone()], "附上资料".into(), true).unwrap();
        let wait = [Some(Destination {
            key: key.clone(),
            wait: true,
        })];
        let report = queued.deliver(&dispatch, &files, &wait).await;
        assert_eq!(report[0].queued, 2);
        assert!(db.has_pending(&key).await.unwrap());
        handle.stop().await.unwrap();
        receiver.stop().await.unwrap();
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn a_received_folder_can_be_forwarded_to_another_contact() {
    use crate::attachments::{Dispatch, ForwardPlan};
    use utalk_core::CheckedOffer;
    tokio::time::timeout(Duration::from_secs(15), async {
        let tmp = tempfile::tempdir().unwrap();
        let db = History::open(&tmp.path().join("forward-folder.db"))
            .await
            .unwrap();
        let folder = tmp.path().join("源/资料");
        fs::create_dir_all(folder.join("子目录")).unwrap();
        fs::write(folder.join("子目录/a.txt"), b"synthetic").unwrap();
        let inbox = tmp.path().join("收到");
        fs::create_dir(&inbox).unwrap();

        // R receives from A and later forwards to C.
        let (r, mut r_events) = launch(
            Config::local("转发人".into()),
            Identity::generate().unwrap(),
        )
        .await;
        let (a, _a_events, r_peer) = connect(&r).await;
        let (c, mut c_events, _) = connect(&r).await;
        let mut journal = Journal::new(db.clone(), None);
        let tree = CheckedOffer::inspect(&folder)
            .await
            .unwrap()
            .folder()
            .unwrap()
            .clone();
        a.offer_folder_for(&r_peer, tree).await.unwrap();
        let (mut from_a, mut to_c, mut done) = (None, None, None);
        while done.is_none() || to_c.is_none() {
            let e = r_events.recv().await.unwrap();
            match &e {
                Event::Online { peer } if peer.addr == a.addr() => from_a = Some(peer.clone()),
                Event::Online { peer } if peer.addr == c.addr() => to_c = Some(peer.clone()),
                Event::Transfer { item } if item.folder && item.stage == Stage::Waiting => {
                    r.accept(item.uid.clone(), inbox.clone()).await.unwrap();
                }
                Event::Transfer { item } if item.folder && item.stage == Stage::Completed => {
                    done = Some(item.uid.clone());
                }
                _ => {}
            }
            journal.push(e).await.unwrap();
        }
        journal.finish().await.unwrap();
        let (from_a, to_c) = (from_a.unwrap(), to_c.unwrap());
        let source = peer_key(&from_a).unwrap();
        let page = db.page(&source, None, "").await.unwrap();
        let id = page
            .messages
            .iter()
            .find(|m| m.transfer.as_ref().is_some_and(|t| t.folder))
            .unwrap()
            .id;
        let plan: ForwardPlan = serde_json::from_value(serde_json::json!({
            "source": source,
            "peer": to_c,
            "target": { "key": peer_key(&to_c).unwrap(), "wait": false },
            "items": [{ "ids": [id], "text": null }],
        }))
        .unwrap();
        let handoffs = Default::default();
        let dispatch = Dispatch {
            db: &db,
            handoffs: &handoffs,
            handle: Some(&r),
            authorize: &|_, _| Ok(()),
        };
        let report = plan.deliver(&dispatch).await.unwrap();
        assert_eq!(report.errors, [None]);
        loop {
            if let Event::Transfer { item } = c_events.recv().await.unwrap()
                && item.stage == Stage::Waiting
            {
                assert!(item.folder);
                assert_eq!(item.file.name, "资料");
                break;
            }
        }
        for h in [a, c, r] {
            h.stop().await.unwrap();
        }
    })
    .await
    .unwrap();
}
