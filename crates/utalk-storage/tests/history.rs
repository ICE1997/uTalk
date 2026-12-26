use std::{
    net::{Ipv4Addr, SocketAddrV4},
    time::Duration,
};
use tokio::{sync::mpsc, time::timeout};
use utalk_core::{Charset, Client, Config, Event, Peer, start};
use utalk_storage::{
    History, PAGE_SIZE,
    journal::{ECHO_KEY, Journal, Notice},
};

fn peer(port: u16) -> Peer {
    Peer {
        addr: SocketAddrV4::new(Ipv4Addr::LOCALHOST, port),
        nick: "测试员".into(),
        user: "user".into(),
        host: "pc".into(),
        group: "研发".into(),
        client: Client::Nwt,
        charset: Charset::Gbk,
        clipboard: false,
    }
}

#[tokio::test]
async fn profiles_and_network_survive_without_messages_and_respect_peer_identity() {
    use utalk_storage::Profile;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("prefs.sqlite3");
    let db = History::open(&path).await.unwrap();
    let mut prefs = db.network().await.unwrap();
    assert!(!prefs.auto_connect && prefs.broadcast && prefs.manual.is_empty());
    prefs.auto_connect = true;
    prefs.manual.push("192.0.2.8".parse().unwrap());
    prefs.adapter = "wired".into();
    db.save_network(&prefs).await.unwrap();
    let person = peer(2425);
    let key = online(&mut Journal::new(db.clone(), None), person.clone()).await;
    let mut profile = Profile {
        peer: person,
        key,
        alias: "  小吴 ".into(),
        category: "设计".into(),
        favorite: true,
        pinned: true,
    };
    db.save_profile(profile.clone()).await.unwrap();
    db.close().await;
    let db = History::open(&path).await.unwrap();
    assert_eq!(db.network().await.unwrap(), prefs);
    assert!(db.threads().await.unwrap().is_empty());
    profile.alias = "小吴".into();
    assert_eq!(db.profiles().await.unwrap(), [profile.clone()]);
    let mut wrong = profile.clone();
    wrong.peer.user = "different".into();
    assert!(db.save_profile(wrong).await.is_err());
    profile.alias = "超".repeat(33);
    assert!(db.save_profile(profile.clone()).await.is_err());
    profile.alias.clear();
    profile.category.clear();
    profile.favorite = false;
    profile.pinned = false;
    assert!(db.save_profile(profile).await.unwrap().is_none());
    assert!(db.profiles().await.unwrap().is_empty());
}
async fn online(j: &mut Journal, peer: Peer) -> String {
    let Some(Notice::Online { key, .. }) = j.push(Event::Online { peer }).await.unwrap() else {
        panic!()
    };
    key
}

#[tokio::test]
async fn reopen_preserves_unread_order_and_ack_without_packet_collision() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("test.sqlite3");
    let db = History::open(&path).await.unwrap();
    let mut j = Journal::new(db.clone(), None);
    let a = peer(2425);
    let b = peer(2426);
    let first = online(&mut j, a.clone()).await;
    let second = online(&mut j, b.clone()).await;
    assert!(db.threads().await.unwrap().is_empty());
    for p in [&a, &b] {
        j.push(Event::Outgoing {
            addr: p.addr,
            id: 71,
            text: "发出".into(),
        })
        .await
        .unwrap();
    }
    j.push(Event::Delivered {
        addr: a.addr,
        id: 71,
    })
    .await
    .unwrap();
    j.push(Event::Incoming {
        addr: a.addr,
        id: u64::MAX,
        text: "你好：本地记录".into(),
    })
    .await
    .unwrap();
    j.finish().await.unwrap();
    db.close().await;
    let db = History::open(&path).await.unwrap();
    let rows = db.threads().await.unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].key, first);
    assert_eq!(rows[0].unread, 1);
    assert_eq!(rows[0].last.packet, u64::MAX.to_string());
    assert_eq!(rows[1].key, second);
    assert_eq!(rows[1].last.status.as_deref(), Some("timeout"));
    assert_eq!(rows[1].unread, 0);
    let page = db.page(&first, None, "").await.unwrap();
    assert_eq!(page.messages[0].status.as_deref(), Some("delivered"));
    db.mark_read(&first, rows[1].last.id).await.unwrap();
    assert_eq!(db.threads().await.unwrap()[0].unread, 1);
    db.mark_read(&first, rows[0].last.id).await.unwrap();
    db.mark_read(&first, page.messages[0].id).await.unwrap();
    assert_eq!(db.threads().await.unwrap()[0].unread, 0);
    db.close().await;
}

#[tokio::test]
async fn pages_with_literal_search_and_changing_user() {
    let dir = tempfile::tempdir().unwrap();
    let db = History::open(&dir.path().join("test.sqlite3"))
        .await
        .unwrap();
    let mut j = Journal::new(db.clone(), None);
    let mut a = peer(2425);
    let key = online(&mut j, a.clone()).await;
    for i in 0..=PAGE_SIZE {
        j.push(Event::Incoming {
            addr: a.addr,
            id: i as u64,
            text: format!("中文\\Alpha %_ ' {i}"),
        })
        .await
        .unwrap();
    }
    let newest = db.page(&key, None, "中").await.unwrap();
    assert_eq!(newest.messages.len(), PAGE_SIZE as usize);
    assert!(newest.more);
    let older = db
        .page(&key, Some(newest.messages[0].id), "")
        .await
        .unwrap();
    assert_eq!(older.messages.len(), 1);
    assert_eq!(older.messages[0].packet, "0");
    assert!(!older.more);
    assert_eq!(
        db.page(&key, None, "alpha %_ ' 21")
            .await
            .unwrap()
            .messages
            .len(),
        1
    );
    assert!(
        db.page(&key, None, "%__")
            .await
            .unwrap()
            .messages
            .is_empty()
    );
    assert!(
        db.page(&key, None, "' OR 1=1 --")
            .await
            .unwrap()
            .messages
            .is_empty()
    );
    a.user = "second".into();
    let new = online(&mut j, a.clone()).await;
    assert_ne!(key, new);
    assert!(db.page(&new, None, "").await.unwrap().messages.is_empty());
    db.close().await;
}

#[tokio::test]
async fn loopback_keeps_a_single_thread_across_ports_and_recovers_pending() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("test.sqlite3");
    let db = History::open(&path).await.unwrap();
    for port in [39101, 39102] {
        let a = peer(port);
        let mut j = Journal::new(db.clone(), Some(a.addr));
        assert!(
            j.push(Event::Online { peer: peer(1234) })
                .await
                .unwrap()
                .is_none()
        );
        assert_eq!(online(&mut j, a.clone()).await, ECHO_KEY);
        j.push(Event::Outgoing {
            addr: a.addr,
            id: 1,
            text: "测试".into(),
        })
        .await
        .unwrap();
        if port == 39102 {
            j.push(Event::Delivered {
                addr: a.addr,
                id: 1,
            })
            .await
            .unwrap();
        }
    }
    db.close().await;
    let db = History::open(&path).await.unwrap();
    assert_eq!(db.threads().await.unwrap().len(), 1);
    let rows = db.page(ECHO_KEY, None, "").await.unwrap().messages;
    assert_eq!(rows[0].status.as_deref(), Some("timeout"));
    assert_eq!(rows[1].status.as_deref(), Some("delivered"));
    db.close().await;
}

#[tokio::test]
async fn actual_udp_round_trip_persists_in_order() {
    let dir = tempfile::tempdir().unwrap();
    let db = History::open(&dir.path().join("test.sqlite3"))
        .await
        .unwrap();
    let (tx, mut rx) = mpsc::unbounded_channel();
    let (other_tx, mut other_rx) = mpsc::unbounded_channel();
    let b = start(Config::local("乙".into()), move |e| {
        let _ = other_tx.send(e);
    })
    .await
    .unwrap();
    let mut config = Config::local("甲".into());
    config.targets.push(b.addr());
    let a = start(config, move |e| {
        let _ = tx.send(e);
    })
    .await
    .unwrap();
    let mut j = Journal::new(db.clone(), Some(b.addr()));
    timeout(Duration::from_secs(4), async {
        a.discover().await.unwrap();
        let entry = rx.recv().await.unwrap();
        assert!(matches!(
            j.push(entry).await.unwrap(),
            Some(Notice::Online { .. })
        ));
        a.send(b.addr(), "你好，SQLite 😀".into()).await.unwrap();
        while let Some(e) = other_rx.recv().await {
            if let Event::Incoming { addr, text, .. } = e {
                b.send(addr, text).await.unwrap();
                break;
            }
        }
        for _ in 0..3 {
            j.push(rx.recv().await.unwrap()).await.unwrap();
        }
    })
    .await
    .unwrap();
    a.stop().await.unwrap();
    b.stop().await.unwrap();
    j.finish().await.unwrap();
    let messages = db.page(ECHO_KEY, None, "").await.unwrap().messages;
    assert_eq!(messages.len(), 2);
    assert_eq!(messages[0].status.as_deref(), Some("delivered"));
    assert_eq!(messages[1].text, "你好，SQLite 😀");
    assert!(messages[1].status.is_none());
    db.close().await;
}

#[tokio::test]
async fn attachment_uses_one_message_survives_search_and_cancels_after_restart() {
    use utalk_core::{Stage, Transfer};
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("history.sqlite3");
    let db = History::open(&path).await.unwrap();
    let mut j = Journal::new(db.clone(), None);
    let p = peer(2425);
    let key = online(&mut j, p.clone()).await;
    let mut item:Transfer=serde_json::from_value(serde_json::json!({
        "uid":"first","addr":p.addr,"packet":42,"file":{"id":17,"name":"表格.csv","size":20,"modified":0,"image":false},
        "stage":"waiting","done":0,"outgoing":false
    })).unwrap();
    for stage in [Stage::Waiting, Stage::Transferring, Stage::Completed] {
        item.stage = stage;
        if stage == Stage::Completed {
            j.push(Event::Offline { addr: p.addr }).await.unwrap();
            let mut other = p.clone();
            other.host = "new-host".into();
            assert_ne!(key, online(&mut j, other).await);
            item.done = 20;
            item.path = Some(dir.path().join("表格.csv"));
        }
        let notice = j
            .push(Event::Transfer { item: item.clone() })
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            matches!(notice, Notice::Message { .. }),
            stage == Stage::Waiting
        );
        if let Notice::Transfer { key: actual, .. } = notice {
            assert_eq!(actual, key);
        }
    }
    let page = db.page(&key, None, "表格").await.unwrap();
    assert_eq!(page.messages.len(), 1);
    assert_eq!(page.messages[0].transfer.as_ref().unwrap().done, 20);
    let thread = db.threads().await.unwrap().pop().unwrap();
    assert_eq!(thread.unread, 1);
    assert_eq!(thread.last.transfer.unwrap().stage, Stage::Completed);
    online(&mut j, p.clone()).await;
    item.uid = "second".into();
    item.outgoing = true;
    item.stage = Stage::Queued;
    j.push(Event::Transfer { item: item.clone() })
        .await
        .unwrap();
    item.stage = Stage::Waiting;
    assert!(matches!(
        j.push(Event::Transfer { item: item.clone() })
            .await
            .unwrap(),
        Some(Notice::Transfer { .. })
    ));
    item.uid = "third".into();
    item.stage = Stage::Queued;
    j.push(Event::Transfer { item }).await.unwrap();
    drop(j);
    db.close().await;
    let db = History::open(&path).await.unwrap();
    let rows = db.recent_transfers().await.unwrap();
    assert_eq!(rows.len(), 3);
    assert_eq!(rows[0].item.stage, Stage::Cancelled);
    assert_eq!(rows[1].item.stage, Stage::Cancelled);
    assert_eq!(db.transfer("first").await.unwrap().stage, Stage::Completed);
    assert_eq!(db.threads().await.unwrap()[0].unread, 1);
    db.close().await;
}
#[test]
fn v03_peer_without_clipboard_capability_defaults_to_file_fallback() {
    let mut old = serde_json::to_value(peer(2425)).unwrap();
    old.as_object_mut().unwrap().remove("clipboard");
    let restored: Peer = serde_json::from_value(old).unwrap();
    assert_eq!(restored, peer(2425));
}

#[tokio::test]
async fn overlapping_markers_only_remove_rendered_incoming_rows() {
    let dir = tempfile::tempdir().unwrap();
    let db = History::open(&dir.path().join("test.sqlite3"))
        .await
        .unwrap();
    assert_eq!(db.unread_total().await.unwrap(), 0);
    let mut journal = Journal::new(db.clone(), None);
    let a = peer(2425);
    let b = peer(2426);
    let key = online(&mut journal, a.clone()).await;
    online(&mut journal, b.clone()).await;
    for (i, addr) in [a.addr, a.addr, b.addr, a.addr].into_iter().enumerate() {
        journal
            .push(Event::Incoming {
                addr,
                id: i as u64,
                text: "收到".into(),
            })
            .await
            .unwrap();
    }
    let rows = db.page(&key, None, "").await.unwrap().messages;
    assert_eq!(db.unread_total().await.unwrap(), 4);
    assert_eq!(db.mark_read(&key, i64::MAX).await.unwrap(), 0);
    let (first, second) = tokio::join!(
        db.mark_read(&key, rows[0].id),
        db.mark_read(&key, rows[1].id)
    );
    assert_eq!(first.unwrap() + second.unwrap(), 2);
    assert_eq!(db.unread_total().await.unwrap(), 2);
    assert_eq!(db.mark_read(&key, rows[2].id).await.unwrap(), 1);
    assert_eq!(db.unread_total().await.unwrap(), 1);
    db.close().await;
}

#[tokio::test]
async fn attachment_archive_paginates_without_crossing_threads_or_matching_wildcards() {
    use utalk_core::{Stage, Transfer};
    use utalk_storage::{FileFilter, FileStatus};
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("archive.sqlite3");
    let db = History::open(&path).await.unwrap();
    let mut j = Journal::new(db.clone(), None);
    let first = peer(2425);
    let second = peer(2426);
    let key = online(&mut j, first.clone()).await;
    online(&mut j, second.clone()).await;
    for i in 0..103 {
        let mut t:Transfer=serde_json::from_value(serde_json::json!({
            "uid":format!("batch{i}"),"packet":i,"addr":if i==0{second.addr}else{first.addr},
            "file":{"id":i,"name":if i<3{"样本%_.PNG"}else if i==101{"较新.jpg"}else{"报价单.xlsx"},"image":false,"modified":10,"size":23},
            "stage":"waiting","outgoing":i%2==0,"done":0
        })).unwrap();
        j.push(Event::Transfer { item: t.clone() }).await.unwrap();
        t.stage = if i == 2 {
            Stage::Expired
        } else {
            Stage::Completed
        };
        j.push(Event::Transfer { item: t }).await.unwrap();
    }
    let [previous, next] = db.adjacent_images("batch1").await.unwrap();
    assert!(previous.is_none());
    assert_eq!(next.unwrap().uid, "batch101");
    let recent = db.recent_transfers().await.unwrap();
    assert_eq!(recent.len(), 100);
    let old = db
        .file_page(FileFilter {
            key: Some(key.clone()),
            before: Some(recent.last().unwrap().id),
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(old.len(), 2);
    let failed = db
        .file_page(FileFilter {
            query: "%_".into(),
            images: true,
            status: FileStatus::Failed,
            outgoing: Some(true),
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(failed.len(), 1);
    assert_eq!(failed[0].item.uid, "batch2");
    assert_eq!(db.transfer_peer("batch2").await.unwrap(), (key, first));
    db.set_download_dir(Some("目录 A")).await.unwrap();
    db.close().await;
    let db = History::open(&path).await.unwrap();
    assert_eq!(db.download_dir().await.unwrap().as_deref(), Some("目录 A"));
    db.set_download_dir(None).await.unwrap();
    assert!(db.download_dir().await.unwrap().is_none());
}
