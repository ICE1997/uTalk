use std::net::{Ipv4Addr, SocketAddrV4};
use utalk_domain::{Charset, Classic, Client, Event, FileSnapshot, Peer, Seat};
use utalk_storage::{
    History, PAGE_SIZE,
    journal::{ECHO_KEY, Journal, Notice},
    outbox::{SubmissionMode, TextSubmission},
};

fn new_id() -> String {
    uuid::Uuid::new_v4().simple().to_string()
}

fn attachment(path: std::path::PathBuf) -> FileSnapshot {
    FileSnapshot {
        path,
        size: 3,
        items: None,
        modified: std::time::SystemTime::UNIX_EPOCH,
        digest: [0x5a; 32],
    }
}

/// A database as 1.7/1.8 left it: the frozen baseline tables, unversioned.
async fn legacy_db(path: &std::path::Path) -> sqlx::SqlitePool {
    let old = sqlx::SqlitePool::connect_with(
        sqlx::sqlite::SqliteConnectOptions::new()
            .filename(path)
            .create_if_missing(true),
    )
    .await
    .unwrap();
    sqlx::raw_sql(include_str!("../src/schema/baseline.sql"))
        .execute(&old)
        .await
        .unwrap();
    sqlx::query("INSERT INTO installation VALUES(1,'legacy')")
        .execute(&old)
        .await
        .unwrap();
    old
}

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
        replies: false,
        folders: false,
        resume: false,
        node: None,
        fingerprint: None,
        changed: false,
        discovery_only: false,
        nwt_uid: None,
        native_profile: false,
        native_info: Default::default(),
        native_chat: false,
        native_file_port: None,
        nwt_thread: false,
    }
}

#[tokio::test]
async fn profiles_and_network_survive_without_messages_and_respect_peer_identity() {
    use utalk_storage::Profile;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("prefs.sqlite3");
    let db = History::open(&path).await.unwrap();
    let mut prefs = db.network().await.unwrap();
    assert!(prefs.auto_connect && prefs.broadcast && prefs.manual.is_empty());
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
    assert_eq!(db.clear_nwt().await.unwrap(), 1);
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
async fn batch_receipts_follow_rows_across_reordered_acks_and_reused_packet_ids() {
    let dir = tempfile::tempdir().unwrap();
    let db = History::open(&dir.path().join("batch.db")).await.unwrap();
    let mut journal = Journal::new(db, None);
    let p = peer(2425);
    let addr = p.addr;
    online(&mut journal, p).await;
    let outgoing = |id, uid: Option<&str>| Event::Outgoing {
        addr,
        id,
        text: "相同正文".into(),
        document: None,
        batch_item: uid.map(String::from),
    };
    let mut rows = vec![];
    for event in [
        outgoing(8, Some("first")),
        outgoing(9, Some("second")),
        outgoing(10, None),
    ] {
        let Some(Notice::Message { message, .. }) = journal.push(event).await.unwrap() else {
            panic!("expected a committed row");
        };
        rows.push(message.id);
    }
    for (id, uid, row) in [
        (9, Some("second"), rows[1]),
        (10, None, rows[2]),
        (8, Some("first"), rows[0]),
    ] {
        let event = Event::Delivered { addr, id };
        assert!(matches!(
            journal.push(event.clone()).await.unwrap(),
            Some(Notice::Receipt { batch_item, id, delivered: true, .. })
                if id == row && batch_item.as_deref() == uid
        ));
        assert!(journal.push(event).await.unwrap().is_none());
    }
    journal.push(outgoing(8, Some("third"))).await.unwrap();
    assert!(matches!(
        journal.push(Event::Timeout { addr, id: 8 }).await.unwrap(),
        Some(Notice::Receipt { batch_item, delivered: false, .. })
            if batch_item.as_deref() == Some("third")
    ));
}

#[tokio::test]
async fn unread_and_native_quotes_survive_reload_without_matching_ambiguous_text() {
    let dir = tempfile::tempdir().unwrap();
    let db = History::open(&dir.path().join("unread.db")).await.unwrap();
    let mut j = Journal::new(db.clone(), None);
    let mut p = peer(2425);
    p.native_chat = true;
    p.client = Client::Nwt;
    p.nwt_uid = Some("b".repeat(32));
    let key = online(&mut j, p.clone()).await;
    for (id, text) in [
        (1, "原文"),
        (2, "> 原文\r\n是的"),
        (3, "原文"),
        (4, "> 原文\n歧义"),
    ] {
        j.push(Event::Incoming {
            segment: 0,
            document: None,
            addr: p.addr,
            id,
            text: text.into(),
        })
        .await
        .unwrap();
    }
    let messages = db.page(&key, None, "").await.unwrap().messages;
    assert_eq!(messages[1].quote.as_ref().unwrap().target, Some(1));
    assert_eq!(messages[1].text, "是的");
    assert_eq!(messages[3].text, "> 原文\n歧义");
    assert_eq!(db.threads().await.unwrap()[0].first_unread, Some(1));
    db.mark_read(&key, 4).await.unwrap();
    assert_eq!(db.mark_unread(&key).await.unwrap(), Some(4));
    assert_eq!(db.unread_total().await.unwrap(), 1);
    assert_eq!(db.threads().await.unwrap()[0].first_unread, Some(4));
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
            batch_item: None,
            document: None,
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
        segment: 0,
        document: None,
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
            segment: 0,
            document: None,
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
            batch_item: None,
            document: None,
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
async fn attachment_uses_one_message_survives_search_and_cancels_after_restart() {
    use utalk_domain::{Stage, Transfer};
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
            j.push(Event::Offline {
                addr: p.addr,
                last_seen: 1,
            })
            .await
            .unwrap();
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
    let interrupted = db
        .file_page(utalk_storage::FileFilter {
            status: utalk_storage::FileStatus::Interrupted,
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(interrupted.len(), 2);
    assert!(
        interrupted
            .iter()
            .all(|r| r.item.interrupted && !r.item.paused)
    );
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
                segment: 0,
                document: None,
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
    use utalk_domain::{Stage, Transfer};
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

#[tokio::test]
async fn migration_06_search_context_bookmarks_and_deletion_are_thread_safe() {
    use utalk_storage::{Change, Search};
    let d = tempfile::tempdir().unwrap();
    let path = d.path().join("history.db");
    let old = sqlx::SqlitePool::connect_with(
        sqlx::sqlite::SqliteConnectOptions::new()
            .filename(&path)
            .create_if_missing(true),
    )
    .await
    .unwrap();
    let schema = include_str!("../src/schema/baseline.sql")
        .split("-- Keep ids")
        .next()
        .unwrap();
    sqlx::raw_sql(schema).execute(&old).await.unwrap();
    let p = peer(2425);
    let key = serde_json::to_string(&(p.addr, &p.user, &p.host)).unwrap();
    sqlx::query("INSERT INTO conversations(thread,peer_json) VALUES(?,?)")
        .bind(&key)
        .bind(serde_json::to_string(&p).unwrap())
        .execute(&old)
        .await
        .unwrap();
    sqlx::query("INSERT INTO messages(id,thread,packet,body,sent_at) VALUES(99,?,'555','中文全文 %_ AB\"CD',222)").bind(&key).execute(&old).await.unwrap();
    sqlx::query("INSERT INTO downloads(id,directory) VALUES(1,'旧目录')")
        .execute(&old)
        .await
        .unwrap();
    old.close().await;
    let db = History::open(&path).await.unwrap();
    println!("SQLite FTS5 trigram enabled = {}", db.indexed());
    for query in ["中文全文", "全文", "文", " %_", "ab\"cd", "全文 %_"] {
        let hits = db
            .search(Search {
                query: query.into(),
                ..Default::default()
            })
            .await
            .unwrap();
        assert_eq!(hits[0].message.id, 99);
    }
    assert_eq!(db.download_dir().await.unwrap().unwrap(), "旧目录");
    let mut j = Journal::new(db.clone(), None);
    assert_eq!(online(&mut j, p.clone()).await, key);
    let other = online(&mut j, peer(9000)).await;
    for id in 1..=120 {
        j.push(Event::Incoming {
            segment: 0,
            document: None,
            addr: p.addr,
            id,
            text: format!("测试文档 {id}"),
        })
        .await
        .unwrap();
    }
    let hits = db
        .search(Search {
            query: "测试文档".into(),
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(hits.len(), 50);
    assert_eq!(
        db.search(Search {
            query: "测试文档".into(),
            before: Some(hits[49].message.id),
            ..Default::default()
        })
        .await
        .unwrap()[0]
            .message
            .id,
        169
    );
    let context = db.around(&key, 145).await.unwrap();
    assert_eq!(context.messages.len(), 50);
    assert_eq!(context.messages[24].id, 145);
    assert!(context.more && db.around(&other, 145).await.is_err());
    db.change(
        &key,
        Change::Star {
            ids: vec![99, 150],
            value: true,
        },
    )
    .await
    .unwrap();
    db.change(&other, Change::Delete { ids: vec![99] })
        .await
        .unwrap();
    db.change(&key, Change::Mute { value: true }).await.unwrap();
    db.change(&key, Change::Hide { through: 219 })
        .await
        .unwrap();
    assert!(db.threads().await.unwrap()[0].hidden);
    assert_eq!(db.unread_total().await.unwrap(), 0);
    db.change(&key, Change::Clear { through: 219 })
        .await
        .unwrap();
    assert!(
        db.search(Search {
            starred: true,
            ..Default::default()
        })
        .await
        .unwrap()
        .is_empty()
    );
    assert!(
        db.search(Search {
            query: "中文全文".into(),
            ..Default::default()
        })
        .await
        .unwrap()
        .is_empty()
    );
    j.push(Event::Incoming {
        segment: 0,
        document: None,
        addr: p.addr,
        id: 600,
        text: "新消息".into(),
    })
    .await
    .unwrap();
    let thread = &db.threads().await.unwrap()[0];
    assert!(!thread.hidden && thread.last.id > 219 && thread.unread == 1);
    db.close().await;
    let db = History::open(&path).await.unwrap();
    assert!(db.is_muted(&key).await.unwrap());
}

#[tokio::test]
async fn quote_uses_direction_and_packet_within_original_thread() {
    use utalk_storage::{Change, Search};
    let dir = tempfile::tempdir().unwrap();
    let db = History::open(&dir.path().join("quote.db")).await.unwrap();
    let mut j = Journal::new(db.clone(), None);
    let p = peer(2425);
    let key = online(&mut j, p.clone()).await;
    let addr = p.addr;
    j.push(Event::Incoming {
        segment: 0,
        document: None,
        addr,
        id: 8,
        text: "同一条".into(),
    })
    .await
    .unwrap();
    j.push(Event::Outgoing {
        batch_item: None,
        document: None,
        addr,
        id: 8,
        text: "同一条".into(),
    })
    .await
    .unwrap();
    assert!(
        db.change(&key, Change::Delete { ids: vec![2] })
            .await
            .is_err()
    );
    j.push(Event::Delivered { addr, id: 8 }).await.unwrap();
    j.push(Event::Reply {
        document: None,
        addr,
        id: 9,
        text: "回信".into(),
        outgoing: false,
        quote: utalk_domain::Quote {
            packet: 8,
            mine: true,
            local: None,
            excerpt: "同一条".into(),
        },
    })
    .await
    .unwrap();
    let last = db.get_message(&key, 3).await.unwrap();
    assert_eq!(last.quote.unwrap().target, Some(2));
    db.change(
        &key,
        Change::Star {
            ids: vec![3],
            value: true,
        },
    )
    .await
    .unwrap();
    db.change(&key, Change::Delete { ids: vec![2] })
        .await
        .unwrap();
    let hits = db
        .search(Search {
            starred: true,
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(hits.len(), 1);
    assert!(hits[0].message.quote.as_ref().unwrap().target.is_none());
    assert_eq!(
        db.export_page(&key, 0, i64::MAX, 0, 3).await.unwrap().len(),
        2
    );
    assert!(db.export_page(&key, 0, 1, 0, 3).await.unwrap().is_empty());
}

#[tokio::test]
async fn classic_posts_keep_sender_scope_unread_and_no_receipt_after_reopen() {
    use utalk_domain::rooms::*;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("classic.db");
    let db = History::open(&path).await.unwrap();
    let mut journal = Journal::new(db.clone(), None);
    let me = Member {
        id: db.book().await.unwrap().me,
        nick: "甲".into(),
        joined: true,
    };
    let remote = Member {
        id: new_id(),
        nick: "乙".into(),
        joined: true,
    };
    let seat = Seat {
        me: me.id.clone(),
        state: State::Active,
        native: Some(Classic::default()),
        room: Room {
            id: format!("nwt:{}", new_id()),
            owner: remote.id.clone(),
            name: "研发".into(),
            announcement: "会议".into(),
            version: 4,
            members: vec![me.clone(), remote.clone()],
        },
    };
    let key = seat.key();
    let id = new_id();
    let post = |sender: &Member| {
        Event::Space(Box::new(Update::Message {
            seat: seat.clone(),
            packet: 5,
            text: "原生群聊".into(),
            file: None,
            details: Box::new(Details {
                document: None,
                id: id.clone(),
                author: sender.clone(),
                reply: None,
                mentions: vec![],
                deliveries: if sender == &me {
                    vec![Delivery {
                        individual: false,
                        summary: None,
                        member: remote.clone(),
                        status: "sent".into(),
                        uid: None,
                        route: None,
                    }]
                } else {
                    vec![]
                },
            }),
        }))
    };
    journal
        .push(Event::Space(Box::new(Update::Roster(seat.clone()))))
        .await
        .unwrap();
    journal.push(post(&remote)).await.unwrap();
    journal.push(post(&me)).await.unwrap();
    drop(journal);
    drop(db);
    let db = History::open(&path).await.unwrap();
    let mut journal = Journal::new(db.clone(), None);
    assert!(journal.push(post(&remote)).await.unwrap().is_none());
    assert_eq!(
        db.get_message(&key, 1)
            .await
            .unwrap()
            .details
            .unwrap()
            .author,
        remote
    );
    assert_eq!(
        db.get_message(&key, 2).await.unwrap().status.as_deref(),
        Some("sent")
    );
    assert!(
        db.book().await.unwrap().seats[&seat.room.id]
            .native
            .is_some()
    );
    assert_eq!(db.threads().await.unwrap()[0].unread, 1);
    // A repeated transfer after restart keeps the original card and unread count.
    use utalk_domain::{Stage, Transfer};
    let mut attachment = post(&remote);
    let Event::Space(update) = &mut attachment else {
        unreachable!()
    };
    let Update::Message { file, details, .. } = update.as_mut() else {
        unreachable!()
    };
    details.id = new_id();
    let mut item:Transfer=serde_json::from_value(serde_json::json!({
        "uid":"repeat","classic_document":details.id,"addr":peer(2425).addr,"packet":42,"file":{"id":17,"name":"表格.csv","size":20,"modified":0,"image":false},
        "stage":"waiting","done":0,"outgoing":false,
        "group_share":{"room":seat.room.id,"member":remote.id,"ticket":new_id(),"post":details.id}
    })).unwrap();
    *file = Some(Box::new(item.clone()));
    journal.push(attachment).await.unwrap();
    for stage in [Stage::Completed, Stage::Waiting, Stage::Completed] {
        if stage == Stage::Waiting {
            journal = Journal::new(db.clone(), None);
        }
        item.stage = stage;
        let notice = journal
            .push(Event::Transfer { item: item.clone() })
            .await
            .unwrap();
        if stage == Stage::Waiting {
            assert!(
                matches!(notice,Some(Notice::Revised{key:ref actual,message}) if *actual==key && message.id==3 && message.transfer.as_ref().unwrap().uid=="repeat")
            );
        } else {
            assert!(matches!(notice,Some(Notice::Transfer{key:ref actual,..}) if *actual==key));
        }
    }
    let threads = db.threads().await.unwrap();
    assert_eq!(threads.len(), 1);
    assert_eq!(threads[0].unread, 2);
    let withdraw = |author: String| {
        Event::Space(Box::new(Update::Recall {
            addr: peer(2425).addr,
            room: Some(seat.room.id.clone()),
            author,
            target: item.classic_document.clone().unwrap(),
            outgoing: false,
        }))
    };
    assert!(journal.push(withdraw(new_id())).await.unwrap().is_none());
    assert!(db.transfer("repeat").await.is_ok());
    assert!(
        matches!(journal.push(withdraw(remote.id.clone())).await.unwrap(),Some(Notice::Revised{message,..}) if message.recalled && message.transfer.is_none())
    );
    assert!(db.transfer("repeat").await.is_err());

    // A mixed Classic message has one wire id but distinct local row ids.
    let doc = new_id();
    for index in 0..3 {
        let mut event = post(&remote);
        let Event::Space(update) = &mut event else {
            unreachable!()
        };
        let Update::Message { file, details, .. } = update.as_mut() else {
            unreachable!()
        };
        details.id = new_id();
        details.document = Some(doc.clone());
        if index == 1 {
            let mut image = item.clone();
            image.uid = "inline".into();
            image.classic_document = Some(doc.clone());
            image.group_share = None;
            image.file.image = true;
            *file = Some(Box::new(image));
        }
        journal.push(event).await.unwrap();
    }
    let retract = |author: String| {
        Event::Space(Box::new(Update::Recall {
            addr: peer(2425).addr,
            room: Some(seat.room.id.clone()),
            author,
            target: doc.clone(),
            outgoing: false,
        }))
    };
    assert!(
        journal
            .push(retract(me.id.clone()))
            .await
            .unwrap()
            .is_none()
    );
    assert!(db.transfer("inline").await.is_ok());
    assert!(
        matches!(journal.push(retract(remote.id.clone())).await.unwrap(),
        Some(Notice::Revisions{messages,..}) if messages.len()==3 && messages.iter().all(|m| m.recalled && m.transfer.is_none()))
    );
    assert!(db.transfer("inline").await.is_err());
    assert!(!db.get_message(&key, 1).await.unwrap().recalled);
    assert!(journal.push(retract(remote.id)).await.unwrap().is_none());
}

#[tokio::test]
async fn room_thread_reopens_with_attribution_receipts_search_mute_and_scoped_recall() {
    use utalk_domain::rooms::*;
    use utalk_storage::{Change, Search};
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("groups.db");
    let db = History::open(&path).await.unwrap();
    let mut j = Journal::new(db.clone(), None);
    let a = Member {
        id: db.book().await.unwrap().me,
        nick: "甲".into(),
        joined: true,
    };
    let b = Member {
        id: new_id(),
        nick: "乙".into(),
        joined: true,
    };
    let room = Room {
        id: new_id(),
        version: 1,
        name: "研发".into(),
        owner: a.id.clone(),
        members: vec![a.clone(), b.clone()],
        announcement: "会议".into(),
    };
    let seat = Seat {
        native: None,
        me: a.id.clone(),
        room,
        state: State::Active,
    };
    let key = seat.key();
    let addr = peer(7777).addr;
    let event = |u| Event::Space(Box::new(u));
    j.push(event(Update::Roster(seat.clone()))).await.unwrap();
    let id = new_id();
    let entry = || {
        event(Update::Message {
            seat: seat.clone(),
            packet: 77,
            text: "第一版设计图".into(),
            file: None,
            details: Box::new(Details {
                document: None,
                id: id.clone(),
                author: a.clone(),
                mentions: vec![b.id.clone()],
                reply: None,
                deliveries: vec![Delivery {
                    individual: false,
                    summary: None,
                    member: b.clone(),
                    status: "pending".into(),
                    uid: None,
                    route: Some((addr, 77)),
                }],
            }),
        })
    };
    j.push(entry()).await.unwrap();
    assert!(j.push(entry()).await.is_err());
    j.push(Event::Delivered { addr, id: 77 }).await.unwrap();
    let sent = db.get_message(&key, 1).await.unwrap();
    assert_eq!(sent.status.as_deref(), Some("delivered"));
    assert_eq!(sent.details.unwrap().deliveries[0].status, "delivered");
    let second = new_id();
    j.push(event(Update::Message {
        seat: seat.clone(),
        packet: 77,
        text: "周五开会".into(),
        file: None,
        details: Box::new(Details {
            document: None,
            id: second.clone(),
            author: b.clone(),
            mentions: vec![],
            reply: Some(Snippet {
                id,
                author: a.id.clone(),
                name: a.nick.clone(),
                excerpt: "第一版设计图".into(),
            }),
            deliveries: vec![],
        }),
    }))
    .await
    .unwrap();
    let reply = db.get_message(&key, 2).await.unwrap();
    assert_eq!(reply.quote.unwrap().target, Some(1));
    db.change(&key, Change::Mute { value: true }).await.unwrap();
    let recall = |author: String| {
        event(Update::Recall {
            addr,
            room: Some(seat.room.id.clone()),
            author,
            target: second.clone(),
            outgoing: false,
        })
    };
    assert!(j.push(recall(a.id.clone())).await.unwrap().is_none());
    let search = || Search {
        query: "周五开会".into(),
        ..Default::default()
    };
    assert_eq!(db.search(search()).await.unwrap().len(), 1);
    j.push(recall(b.id)).await.unwrap();
    assert!(db.search(search()).await.unwrap().is_empty());
    db.close().await;
    let db = History::open(&path).await.unwrap();
    let book = db.book().await.unwrap();
    assert_eq!(book.me, a.id);
    assert_eq!(book.seats[&seat.room.id].room, seat.room);
    assert!(db.is_muted(&key).await.unwrap());
    assert!(db.get_message(&key, 2).await.unwrap().recalled);
    assert_eq!(db.threads().await.unwrap().len(), 1);
    assert_eq!(
        db.export_page(&key, 0, i64::MAX, 0, 2).await.unwrap().len(),
        2
    );
    db.close().await;
}

#[tokio::test]
async fn direct_recall_requires_original_device_and_direction() {
    use utalk_domain::rooms::Update;
    let dir = tempfile::tempdir().unwrap();
    let db = History::open(&dir.path().join("recall.db")).await.unwrap();
    let mut j = Journal::new(db.clone(), None);
    let mut p = peer(7777);
    let addr = p.addr;
    let author = new_id();
    p.node = Some(author.clone());
    let key = online(&mut j, p).await;
    j.push(Event::Incoming {
        segment: 0,
        document: None,
        addr,
        id: 1,
        text: "请撤回".into(),
    })
    .await
    .unwrap();
    j.push(Event::Outgoing {
        batch_item: None,
        document: None,
        addr,
        id: 1,
        text: "不撤回".into(),
    })
    .await
    .unwrap();
    let revoke = |author| {
        Event::Space(Box::new(Update::Recall {
            author,
            addr,
            target: "1".into(),
            room: None,
            outgoing: false,
        }))
    };
    assert!(j.push(revoke(new_id())).await.unwrap().is_none());
    j.push(revoke(author)).await.unwrap();
    assert!(db.get_message(&key, 1).await.unwrap().recalled);
    assert_eq!(db.get_message(&key, 2).await.unwrap().text, "不撤回");
    db.close().await;
}

#[tokio::test]
async fn device_history_moves_and_restore_rolls_back_on_partial_failure() {
    let dir = tempfile::tempdir().unwrap();
    let db = History::open(&dir.path().join("local.db")).await.unwrap();
    let mut j = Journal::new(db.clone(), None);
    let mut p = peer(2425);
    p.fingerprint = Some("ad".repeat(32));
    let key = online(&mut j, p.clone()).await;
    j.push(Event::Incoming {
        segment: 0,
        document: None,
        addr: p.addr,
        id: 71,
        text: "归档和搜索测试".into(),
    })
    .await
    .unwrap();
    p.addr.set_port(2426);
    assert_eq!(online(&mut j, p.clone()).await, key);
    j.push(Event::Outgoing {
        batch_item: None,
        document: None,
        addr: p.addr,
        id: 72,
        text: "未完成".into(),
    })
    .await
    .unwrap();
    assert_eq!(db.expire_before(i64::MAX).await.unwrap(), 1);
    j.push(Event::Delivered {
        addr: p.addr,
        id: 72,
    })
    .await
    .unwrap();
    let data = db.backup().await.unwrap();
    assert_eq!(db.expire_before(i64::MAX).await.unwrap(), 1);
    db.restore(&data).await.unwrap();
    let mut bad: serde_json::Value = serde_json::from_slice(&data).unwrap();
    bad["rows"][5] = "[[55555]]".into();
    assert!(
        db.restore(&serde_json::to_vec(&bad).unwrap())
            .await
            .is_err()
    );
    assert_eq!(
        db.page(&key, None, "未完成").await.unwrap().messages.len(),
        1
    );
    // Another installation accepts it only while it has no history.
    let other = History::open(&dir.path().join("other.db")).await.unwrap();
    let mut oj = Journal::new(other.clone(), None);
    oj.push(Event::Online { peer: p.clone() }).await.unwrap();
    oj.push(Event::Incoming {
        segment: 0,
        document: None,
        addr: p.addr,
        id: 1,
        text: "own".into(),
    })
    .await
    .unwrap();
    assert!(matches!(
        other.restore(&data).await,
        Err(utalk_storage::Error::ArchiveOtherInstall)
    ));
    other.close().await;
    let empty = History::open(&dir.path().join("empty.db")).await.unwrap();
    empty.restore(&data).await.unwrap();
    assert_eq!(
        empty
            .page(&key, None, "未完成")
            .await
            .unwrap()
            .messages
            .len(),
        1
    );
    empty.close().await;
    db.close().await;
}

#[tokio::test]
async fn legacy_nwt_directory_survives_without_chat_and_never_grants_online_status() {
    use sqlx::Connection;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("directory.sqlite");
    History::open(&path).await.unwrap().close().await;
    // Older versions stored offline cards as a flat Peer without last_seen.
    let addr = "192.0.2.5:2425".parse().unwrap();
    let mut legacy = Peer::nwt_device(addr);
    legacy.nick = "小王".into();
    legacy.group = "总部/财务".into();
    let opts = sqlx::sqlite::SqliteConnectOptions::new().filename(&path);
    let mut conn = sqlx::SqliteConnection::connect_with(&opts).await.unwrap();
    sqlx::query("INSERT INTO nwt_contacts(addr,peer_json) VALUES(?,?)")
        .bind(addr.to_string())
        .bind(serde_json::to_string(&legacy).unwrap())
        .execute(&mut conn)
        .await
        .unwrap();
    conn.close().await.unwrap();
    let db = History::open(&path).await.unwrap();
    let cached = db.nwt_contacts().await.unwrap().pop().unwrap();
    assert_eq!(cached.peer, legacy);
    assert_eq!(cached.last_seen, None);
    let backup = db.backup().await.unwrap();
    assert_eq!(db.clear_nwt().await.unwrap(), 1);
    assert!(db.nwt_contacts().await.unwrap().is_empty());
    db.restore(&backup).await.unwrap();
    let restored = db.nwt_contacts().await.unwrap().pop().unwrap();
    assert_eq!(restored.peer, legacy);
    assert_eq!(restored.last_seen, None);

    let mut j = Journal::new(db.clone(), None);
    let hint = online(&mut j, Peer::nwt_device(addr)).await;
    assert_eq!(hint, cached.key);
    let pending = db.nwt_contacts().await.unwrap().pop().unwrap();
    assert!(pending.peer.discovery_only);
    assert_eq!(pending.peer.nick, "小王");
    assert_eq!(pending.peer.group, "总部/财务");
    let mut p = peer(2425);
    p.addr = addr;
    p.group = "内网通联系人".into();
    let key = online(&mut j, p.clone()).await;
    assert_ne!(key, hint);
    j.push(Event::Offline { addr, last_seen: 1 }).await.unwrap();
    db.close().await;
    let db = History::open(&path).await.unwrap();
    assert!(db.threads().await.unwrap().is_empty());
    let directory = db.nwt_contacts().await.unwrap();
    assert_eq!(directory.len(), 1);
    assert_eq!(directory[0].key, key);
    assert_eq!(directory[0].peer.group, "总部/财务");
    let snapshot = db.backup().await.unwrap();
    let mut j = Journal::new(db.clone(), None);
    p.user = "different".into();
    p.group.clear();
    assert_ne!(online(&mut j, p).await, key);
    assert!(db.nwt_contacts().await.unwrap()[0].peer.group.is_empty());
    assert_eq!(db.clear_nwt().await.unwrap(), 1);
    db.restore(&snapshot).await.unwrap();
    let entry = db.nwt_contacts().await.unwrap().remove(0);
    assert_eq!(entry.key, key);
    assert!(!entry.peer.native_chat && entry.peer.native_file_port.is_none());
    let mut legacy: serde_json::Value = serde_json::from_slice(&snapshot).unwrap();
    legacy["version"] = 1.into();
    legacy["rows"].as_array_mut().unwrap().truncate(10);
    db.restore(&serde_json::to_vec(&legacy).unwrap())
        .await
        .unwrap();
    assert!(db.nwt_contacts().await.unwrap().is_empty());
    db.close().await;
}

#[tokio::test]
async fn older_chat_seeds_last_nwt_user_once_and_clear_keeps_history() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("older.db");
    // An old database without the address book table.
    let old = legacy_db(&path).await;
    let mut p = peer(2425);
    p.addr = "192.0.2.35:2425".parse().unwrap();
    for (id, user) in [(1, "first"), (2, "last")] {
        p.user = user.into();
        let key = utalk_storage::journal::peer_key(&p).unwrap();
        sqlx::query("INSERT INTO conversations(thread,peer_json) VALUES(?,?)")
            .bind(&key)
            .bind(serde_json::to_string(&p).unwrap())
            .execute(&old)
            .await
            .unwrap();
        sqlx::query(
            "INSERT INTO messages(id,thread,packet,body,sent_at,status)
             VALUES(?,?,'1','保留',1,'delivered')",
        )
        .bind(id)
        .bind(&key)
        .execute(&old)
        .await
        .unwrap();
    }
    sqlx::query("DROP TABLE nwt_contacts")
        .execute(&old)
        .await
        .unwrap();
    old.close().await;
    let db = History::open(&path).await.unwrap();
    let entries = db.nwt_contacts().await.unwrap();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].peer.user, "last");
    db.clear_nwt().await.unwrap();
    db.close().await;
    let db = History::open(&path).await.unwrap();
    assert!(db.nwt_contacts().await.unwrap().is_empty());
    assert_eq!(db.threads().await.unwrap().len(), 2);
    db.close().await;
}

#[tokio::test]
async fn nwt_promotion_is_folded_only_for_incoming_text_and_raw_body_is_recoverable() {
    use utalk_storage::Search;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("promo.db");
    let db = History::open(&path).await.unwrap();
    let mut journal = Journal::new(db.clone(), None);
    let a = peer(2425);
    let key = online(&mut journal, a.clone()).await;
    let raw = "1--我在用内网通，比飞鸽改进了很多，你看看。http://www.51nwt.com/feige.htm";
    let incoming = |addr, id| Event::Incoming {
        segment: 0,
        document: None,
        addr,
        id,
        text: raw.into(),
    };
    let Some(Notice::Message { message, .. }) = journal.push(incoming(a.addr, 5)).await.unwrap()
    else {
        panic!()
    };
    let id = message.id;
    assert_eq!(message.text, "1");
    assert_eq!(message.original_text.as_deref(), Some(raw));
    assert_eq!(db.threads().await.unwrap()[0].last.text, "1");
    assert_eq!(db.unread_total().await.unwrap(), 1);
    let snapshot = db.backup().await.unwrap();
    for query in ["飞鸽", "51nwt.com"] {
        assert!(
            db.page(&key, None, query)
                .await
                .unwrap()
                .messages
                .is_empty()
        );
        assert!(
            db.search(Search {
                query: query.into(),
                ..Default::default()
            })
            .await
            .unwrap()
            .is_empty()
        );
    }
    let exported = db.export_page(&key, 0, i64::MAX, 0, id).await.unwrap();
    assert_eq!(exported[0].text, "1");
    let Some(Notice::Message { message: reply, .. }) = journal
        .push(Event::Reply {
            document: None,
            addr: a.addr,
            id: 6,
            text: "知道了".into(),
            outgoing: true,
            quote: utalk_domain::Quote {
                packet: 5,
                mine: false,
                local: Some(id),
                excerpt: "1".into(),
            },
        })
        .await
        .unwrap()
    else {
        panic!()
    };
    assert_eq!(reply.quote.unwrap().target, Some(id));
    journal
        .push(Event::Incoming {
            segment: 0,
            document: None,
            addr: a.addr,
            id: 7,
            text: format!("甲☎\n{raw}"),
        })
        .await
        .unwrap();
    let results = db
        .search(Search {
            query: "甲☎\n1".into(),
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(results.len(), 1);
    assert_eq!(results[0].message.text, "甲☎\n1");
    let mut b = peer(2426);
    b.client = Client::IpMsg;
    online(&mut journal, b.clone()).await;
    for event in [
        incoming(b.addr, 8),
        Event::Outgoing {
            batch_item: None,
            document: None,
            addr: a.addr,
            id: 9,
            text: raw.into(),
        },
    ] {
        let Some(Notice::Message { message, .. }) = journal.push(event).await.unwrap() else {
            panic!()
        };
        assert_eq!(message.text, raw);
        assert!(message.original_text.is_none());
    }
    journal.finish().await.unwrap();
    db.restore(&snapshot).await.unwrap();
    assert_eq!(db.get_message(&key, id).await.unwrap().text, "1");
    assert_eq!(
        db.around(&key, id).await.unwrap().messages[0]
            .original_text
            .as_deref(),
        Some(raw)
    );
    db.close().await;

    // A pre-filter database with no derived metadata keeps the raw body.
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("legacy.db");
    let old = legacy_db(&path).await;
    sqlx::query("INSERT INTO conversations(thread,peer_json) VALUES(?,?)")
        .bind(&key)
        .bind(serde_json::to_string(&a).unwrap())
        .execute(&old)
        .await
        .unwrap();
    sqlx::query("INSERT INTO messages(id,thread,packet,body,sent_at) VALUES(?,?,'5',?,1)")
        .bind(id)
        .bind(&key)
        .bind(raw)
        .execute(&old)
        .await
        .unwrap();
    sqlx::query("DROP TABLE nwt_promotion")
        .execute(&old)
        .await
        .unwrap();
    old.close().await;
    let db = History::open(&path).await.unwrap();
    let restored = db.get_message(&key, id).await.unwrap();
    assert_eq!(restored.text, "1");
    assert_eq!(restored.original_text.as_deref(), Some(raw));
    db.close().await;
}

#[tokio::test]
async fn large_native_directory_survives_restarts_without_duplicating_profiles() {
    directory_restarts(2048).await;
}

#[tokio::test]
#[ignore = "writes an isolated 10k-contact database through the journal"]
async fn ten_thousand_native_contacts() {
    directory_restarts(10_000).await;
}

async fn directory_restarts(total: u32) {
    let start = std::time::Instant::now();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("large.db");
    let db = History::open(&path).await.unwrap();
    let mut journal = Journal::new(db.clone(), None);
    for n in 1..=total {
        let addr = SocketAddrV4::new(
            Ipv4Addr::new(10, 0, (n / 250) as u8, (n % 250 + 1) as u8),
            2425,
        );
        let mut p = Peer::nwt_device(addr);
        p.nwt_uid = Some(format!("{n:032x}"));
        p.native_profile = true;
        p.native_chat = true;
        p.native_file_port = Some(49152);
        p.group = format!("总部/研发/{}组", n % 12);
        p.nick = format!("测试成员{n:04}");
        online(&mut journal, p).await;
    }
    journal.finish().await.unwrap();
    db.close().await;
    println!("journaled {total} native contacts in {:?}", start.elapsed());
    for _ in 0..3 {
        let reload = std::time::Instant::now();
        let db = History::open(&path).await.unwrap();
        let all = db.nwt_contacts().await.unwrap();
        println!(
            "reopened and loaded {} contacts in {:?}",
            all.len(),
            reload.elapsed()
        );
        assert_eq!(all.len(), total as usize);
        assert_eq!(
            all.iter()
                .map(|c| &c.key)
                .collect::<std::collections::HashSet<_>>()
                .len(),
            total as usize
        );
        assert!(all.iter().all(|c| c.last_seen.is_some()
            && !c.peer.native_chat
            && c.peer.native_file_port.is_none()));
        assert!(db.threads().await.unwrap().is_empty());
        db.close().await;
    }
}

#[tokio::test]
async fn existing_ipmsg_thread_survives_alternating_uid_and_plain_announcements() {
    let dir = tempfile::tempdir().unwrap();
    let db = History::open(&dir.path().join("legacy.db")).await.unwrap();
    let mut journal = Journal::new(db.clone(), None);
    let mut p = peer(2425);
    let key = online(&mut journal, p.clone()).await;
    for _ in 0..2 {
        p.nwt_uid = Some("f".repeat(32));
        assert_eq!(online(&mut journal, p.clone()).await, key);
        p.nwt_uid = None;
        assert_eq!(online(&mut journal, p.clone()).await, key);
    }
    db.close().await;
}

#[tokio::test]
async fn last_observation_and_thread_follow_the_right_card_on_ip_reuse() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("last.db");
    let db = History::open(&path).await.unwrap();
    let mut journal = Journal::new(db.clone(), None);
    let mut other = Journal::new(db.clone(), None);
    let mut p = peer(2425);
    p.addr = "192.0.2.88:2425".parse().unwrap();
    let addr = p.addr;
    p.nwt_uid = Some("a".repeat(32));
    let key = online(&mut journal, p.clone()).await;
    let mut beacon = Peer::nwt_device(addr);
    beacon.nwt_uid.clone_from(&p.nwt_uid);
    assert_eq!(online(&mut journal, beacon).await, key);
    let when = db.nwt_contacts().await.unwrap()[0].last_seen.unwrap() + 30_000;
    let event = journal
        .push(Event::Offline {
            addr,
            last_seen: when,
        })
        .await
        .unwrap();
    assert!(matches!(event,Some(Notice::Offline{last_seen:Some(at),..}) if at==when));
    let backup = db.backup().await.unwrap();
    db.clear_nwt().await.unwrap();
    db.restore(&backup).await.unwrap();
    assert_eq!(db.nwt_contacts().await.unwrap()[0].last_seen, Some(when));
    // Both logins and addresses can be identical on two different devices.
    assert_eq!(online(&mut journal, p.clone()).await, key);
    p.nwt_uid = Some("b".repeat(32));
    let second = online(&mut other, p.clone()).await;
    assert_ne!(key, second);
    journal
        .push(Event::Offline {
            addr,
            last_seen: when + 50_000,
        })
        .await
        .unwrap();
    let rows = db.nwt_contacts().await.unwrap();
    assert_eq!(rows.len(), 2);
    assert!(
        rows.iter()
            .find(|e| e.key == second)
            .unwrap()
            .last_seen
            .unwrap()
            < when + 50_000
    );
    other
        .push(Event::Offline {
            addr,
            last_seen: when + 60_000,
        })
        .await
        .unwrap();
    db.close().await;
    let db = History::open(&path).await.unwrap();
    assert_eq!(
        db.nwt_contacts()
            .await
            .unwrap()
            .iter()
            .find(|e| e.key == second)
            .unwrap()
            .last_seen,
        Some(when + 60_000)
    );
    db.close().await;
}

#[tokio::test]
async fn native_directory_roams_and_keeps_displaced_offline_devices_separate() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("native.db");
    let db = History::open(&path).await.unwrap();
    let mut j = Journal::new(db.clone(), None);
    let addr = "192.0.2.9:2425".parse().unwrap();
    let mut first = Peer::nwt_device(addr);
    first.nwt_uid = Some("a".repeat(32));
    let key = online(&mut j, first.clone()).await;
    first.nick = "张工".into();
    first.native_profile = true;
    first.group = "总部/工程/一组".into();
    assert_eq!(online(&mut j, first.clone()).await, key);
    j.push(Event::Offline { addr, last_seen: 1 }).await.unwrap();
    let mut second = Peer::nwt_device(addr);
    second.nwt_uid = Some("b".repeat(32));
    let other = online(&mut j, second.clone()).await;
    assert_ne!(other, key);
    let all = db.nwt_contacts().await.unwrap();
    assert_eq!(all.len(), 2);
    assert_eq!(all.iter().find(|p| p.key == other).unwrap().peer, second);
    let snapshot = db.backup().await.unwrap();
    db.clear_nwt().await.unwrap();
    db.restore(&snapshot).await.unwrap();
    let moved = "192.0.2.19:2425".parse().unwrap();
    let mut chat = peer(2425);
    chat.addr = moved;
    chat.nwt_uid = first.nwt_uid;
    chat.group = "内网通联系人".into();
    let new_key = online(&mut j, chat.clone()).await;
    assert_ne!(key, new_key);
    let all = db.nwt_contacts().await.unwrap();
    assert_eq!(all.len(), 2);
    let relocated = &all.iter().find(|p| p.key == new_key).unwrap().peer;
    assert_eq!(relocated.nick, "张工");
    assert_eq!(relocated.group, first.group);
    assert!(!relocated.discovery_only);
    chat.native_profile = true;
    chat.nick = "张明".into();
    chat.group.clear();
    online(&mut j, chat).await;
    db.close().await;
    let db = History::open(&path).await.unwrap();
    let all = db.nwt_contacts().await.unwrap();
    assert_eq!(all.len(), 2);
    let changed = &all.iter().find(|p| p.key == new_key).unwrap().peer;
    assert_eq!(changed.nick, "张明");
    assert_eq!(changed.group, "");
    assert!(db.threads().await.unwrap().is_empty());
    db.close().await;
}

#[tokio::test]
async fn native_text_history_survives_ipmsg_upgrade_receipt_restart_and_reused_ip() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("native-chat.sqlite3");
    let db = History::open(&path).await.unwrap();
    let mut journal = Journal::new(db.clone(), None);
    let addr = "192.0.2.8:2425".parse().unwrap();
    let mut card = Peer::nwt_device(addr);
    card.nwt_uid = Some("b".repeat(32));
    card.nick = "林工".into();
    card.native_profile = true;
    card.native_chat = true;
    card.native_file_port = Some(53121);
    card.native_info.signature = "本机测试".into();
    card.native_info.status = Some(utalk_domain::NativeStatus::Away);
    card.native_info.custom_avatar = true;
    let key = online(&mut journal, card.clone()).await;
    let id = (1u64 << 61) + 127;
    journal
        .push(Event::Outgoing {
            batch_item: None,
            document: None,
            addr,
            id,
            text: "原生聊天 🐈".into(),
        })
        .await
        .unwrap();
    let mut ipmsg = card.clone();
    ipmsg.discovery_only = false;
    ipmsg.user = "desk".into();
    ipmsg.host = "host".into();
    assert_eq!(online(&mut journal, ipmsg.clone()).await, key);
    journal.push(Event::Delivered { addr, id }).await.unwrap();
    journal
        .push(Event::Incoming {
            segment: 0,
            document: None,
            addr,
            id: u64::MAX,
            text: "好的\n下午见".into(),
        })
        .await
        .unwrap();
    journal
        .push(Event::Offline { addr, last_seen: 1 })
        .await
        .unwrap();
    db.close().await;
    let db = History::open(&path).await.unwrap();
    let mut journal = Journal::new(db.clone(), None);
    let restored = db.nwt_contacts().await.unwrap().remove(0);
    assert_eq!(restored.key, key);
    assert_eq!(restored.peer.native_info.signature, "本机测试");
    assert!(restored.peer.native_info.custom_avatar);
    assert!(restored.peer.native_info.status.is_none());
    // Multiple discoveries, even before a live card arrives, must preserve the
    // saved name and signature without elevating a placeholder into a session.
    let mut beacon = Peer::nwt_device(addr);
    beacon.nwt_uid = card.nwt_uid.clone();
    for _ in 0..2 {
        assert_eq!(online(&mut journal, beacon.clone()).await, key);
        let cached = db.nwt_contacts().await.unwrap().remove(0).peer;
        assert_eq!(
            (cached.nick.as_str(), cached.native_info.signature.as_str()),
            ("林工", "本机测试")
        );
        assert!(
            cached.native_profile && cached.native_info.status.is_none() && !cached.native_chat
        );
    }
    assert!(
        restored.peer.native_profile
            && !restored.peer.native_chat
            && restored.peer.native_file_port.is_none()
    );
    assert_eq!(online(&mut journal, card.clone()).await, key);
    assert_eq!(db.threads().await.unwrap().len(), 1);
    let rows = db.page(&key, None, "").await.unwrap().messages;
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].packet, id.to_string());
    assert_eq!(rows[0].status.as_deref(), Some("delivered"));
    assert_eq!(rows[0].text, "原生聊天 🐈");
    assert_eq!(rows[1].text, "好的\n下午见");
    card.nwt_uid = Some("c".repeat(32));
    let replacement = online(&mut journal, card).await;
    assert_ne!(replacement, key);
    assert!(
        db.page(&replacement, None, "")
            .await
            .unwrap()
            .messages
            .is_empty()
    );
    db.close().await;
}
#[tokio::test]
async fn deferred_send_is_bound_to_identity_and_never_replays_uncertain_claims() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("outbox.db");
    let db = History::open(&path).await.unwrap();
    let mut p = peer(2425);
    p.client = Client::Nwt;
    p.nwt_uid = Some("a".repeat(32));
    let key = utalk_storage::journal::peer_key(&p).unwrap();
    for s in ["取消", "断电", "已提交"] {
        db.enqueue_text(&key, &p, s).await.unwrap();
    }
    assert!(db.claim_text(&key, &p).await.unwrap().is_none());
    p.native_chat = true;
    let mut wrong = p.clone();
    wrong.nwt_uid = Some("b".repeat(32));
    assert!(db.claim_text(&key, &wrong).await.unwrap().is_none());
    db.cancel_text(&key, 1).await.unwrap();
    let claimed = db.claim_text(&key, &p).await.unwrap().unwrap();
    assert_eq!(claimed.1, "断电");
    assert!(db.cancel_text(&key, claimed.0).await.is_err());
    db.close().await;
    let db = History::open(&path).await.unwrap();
    assert_eq!(db.queued_texts(&key).await.unwrap()[0].state, "unknown");
    let (id, text) = db.claim_text(&key, &p).await.unwrap().unwrap();
    assert_eq!(text, "已提交");
    db.finish_queued(id, TextSubmission::Accepted)
        .await
        .unwrap();
    assert!(db.claim_text(&key, &p).await.unwrap().is_none());
    db.cancel_text(&key, claimed.0).await.unwrap();
    assert!(db.queued_texts(&key).await.unwrap().is_empty());
}
#[tokio::test]
async fn queued_text_stays_visible_and_is_never_imported_from_backup() {
    use utalk_storage::{Change, Error};
    let dir = tempfile::tempdir().unwrap();
    let db = History::open(&dir.path().join("pending.db")).await.unwrap();
    let mut device = peer(2425);
    device.fingerprint = Some("c".repeat(64));
    let key = utalk_storage::journal::peer_key(&device).unwrap();
    db.enqueue_text(&key, &device, "pending body")
        .await
        .unwrap();
    let data = db.backup().await.unwrap();
    assert!(!String::from_utf8_lossy(&data).contains("pending body"));
    assert!(matches!(db.restore(&data).await, Err(Error::PendingTexts)));
    for operation in [Change::Clear { through: 9 }, Change::Hide { through: 9 }] {
        assert!(matches!(
            db.change(&key, operation).await,
            Err(Error::PendingTexts)
        ));
    }
    let mut other = device.clone();
    other.fingerprint = Some("d".repeat(64));
    assert!(db.claim_text(&key, &other).await.unwrap().is_none());
    other = device.clone();
    other.changed = true;
    assert!(db.claim_text(&key, &other).await.unwrap().is_none());
    other = device.clone();
    other.addr.set_port(2426);
    let (id, _) = db.claim_text(&key, &other).await.unwrap().unwrap();
    db.finish_queued(id, TextSubmission::Accepted)
        .await
        .unwrap();
    db.restore(&data).await.unwrap();
    assert!(db.queued_texts(&key).await.unwrap().is_empty());
}
#[tokio::test]
async fn outbox_deadline_manual_claim_and_cancel_selection_are_atomic() {
    use utalk_storage::outbox::Schedule;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("queue.db");
    let db = History::open(&path).await.unwrap();
    let mut device = peer(2425);
    device.fingerprint = Some("d".repeat(64));
    let key = utalk_storage::journal::peer_key(&device).unwrap();
    for text in ["old", "future", "cancel"] {
        db.schedule_text(
            &key,
            &device,
            text,
            Schedule {
                manual: true,
                ttl: Some(3600),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    }
    let first = db.queued_texts(&key).await.unwrap().remove(0);
    assert!(first.expires.is_some());
    assert!(db.claim_text(&key, &device).await.unwrap().is_none());
    db.schedule_text(
        &key,
        &device,
        "updated",
        Schedule {
            manual: true,
            id: Some(first.id),
            ttl: None,
        },
    )
    .await
    .unwrap();
    assert_eq!(
        db.queued_texts(&key).await.unwrap()[0].expires,
        first.expires
    );
    let (a, b) = tokio::join!(
        db.claim_scheduled(&key, &device, Some(first.id)),
        db.claim_scheduled(&key, &device, Some(first.id))
    );
    let claims: Vec<_> = [a.unwrap(), b.unwrap()].into_iter().flatten().collect();
    assert_eq!(claims, vec![(first.id, "updated".to_string())]);
    assert_eq!(
        db.cancel_pending_texts(&key, &[first.id, 3]).await.unwrap(),
        1
    );
    db.finish_queued(first.id, TextSubmission::Accepted)
        .await
        .unwrap();
    db.close().await;
    let pool =
        sqlx::SqlitePool::connect_with(sqlx::sqlite::SqliteConnectOptions::new().filename(&path))
            .await
            .unwrap();
    sqlx::query("UPDATE outbox SET expires_ms=(unixepoch()-1)*1000,state='waiting'")
        .execute(&pool)
        .await
        .unwrap();
    pool.close().await;
    let db = History::open(&path).await.unwrap();
    assert!(db.claim_text(&key, &device).await.unwrap().is_none());
    assert!(
        db.claim_scheduled(&key, &device, Some(2))
            .await
            .unwrap()
            .is_none()
    );
    assert_eq!(db.queued_texts(&key).await.unwrap()[0].state, "expired");
}
#[tokio::test]
async fn transfer_limits_round_trip_and_reject_invalid_updates() {
    use utalk_domain::TransferLimits;
    let tmp = tempfile::tempdir().unwrap();
    let file = tmp.path().join("settings.sqlite");
    let db = History::open(&file).await.unwrap();
    assert_eq!(
        db.transfer_limits().await.unwrap(),
        TransferLimits::default()
    );
    let settings = TransferLimits {
        parallel: 5,
        upload_kib: 128,
        download_kib: 0,
    };
    db.store_transfer_limits(settings).await.unwrap();
    assert!(
        db.store_transfer_limits(TransferLimits {
            parallel: 0,
            ..settings
        })
        .await
        .is_err()
    );
    db.close().await;
    let db = History::open(&file).await.unwrap();
    assert_eq!(db.transfer_limits().await.unwrap(), settings);
}

#[tokio::test]
async fn classic_documents_ignore_replay_and_only_author_can_recall() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("documents.sqlite");
    let db = History::open(&path).await.unwrap();
    let addr = "192.0.2.8:2425".parse().unwrap();
    let mut card = Peer::nwt_device(addr);
    let uid = "b".repeat(32);
    card.nwt_uid = Some(uid.clone());
    card.native_profile = true;
    card.native_chat = true;
    card.nwt_thread = true;
    let mut j = Journal::new(db.clone(), None);
    let key = online(&mut j, card.clone()).await;
    let doc = "a".repeat(32);
    let incoming = |id, doc: String| Event::Incoming {
        segment: 0,
        addr,
        id,
        text: "内容相同".into(),
        document: Some(doc),
    };
    let recall = |uid: &str, outgoing| {
        Event::Space(Box::new(utalk_domain::rooms::Update::Recall {
            addr,
            room: None,
            target: doc.clone(),
            author: format!("nwt:{uid}"),
            outgoing,
        }))
    };
    j.push(incoming(7, doc.clone())).await.unwrap();
    db.close().await;
    let db = History::open(&path).await.unwrap();
    let mut j = Journal::new(db.clone(), None);
    online(&mut j, card).await;
    assert!(j.push(incoming(77, doc.clone())).await.unwrap().is_none());
    assert!(j.push(incoming(7, "c".repeat(32))).await.unwrap().is_some());
    assert_eq!(db.threads().await.unwrap()[0].unread, 2);
    assert!(
        j.push(recall(&"d".repeat(32), false))
            .await
            .unwrap()
            .is_none()
    );
    assert!(j.push(recall(&uid, true)).await.unwrap().is_none());
    assert!(
        matches!(j.push(recall(&uid,false)).await.unwrap(),Some(Notice::Revised{message,..}) if message.recalled&&message.text=="消息已撤回")
    );
    assert!(j.push(recall(&uid, false)).await.unwrap().is_none());
    assert!(j.push(incoming(80, doc.clone())).await.unwrap().is_none());
    assert_eq!(db.classic_endpoint(&key, &uid).await.unwrap(), addr);
    let output = Event::Outgoing {
        batch_item: None,
        addr,
        id: 7,
        text: "自己的文字".into(),
        document: Some(doc.clone()),
    };
    j.push(output).await.unwrap();
    let image:utalk_domain::Transfer=serde_json::from_value(serde_json::json!({
        "uid":"card","classic_document":doc,"addr":addr,"packet":7,"file":{"id":301,"name":"图.png","size":7,"modified":0,"image":true},
        "stage":"waiting","done":0,"outgoing":true
    })).unwrap();
    j.push(Event::Transfer { item: image }).await.unwrap();
    j.push(Event::Outgoing {
        batch_item: None,
        addr,
        id: 7,
        text: "后文".into(),
        document: Some(doc.clone()),
    })
    .await
    .unwrap();
    assert!(
        matches!(j.push(Event::Delivered{addr,id:7}).await.unwrap(), Some(Notice::Revisions{messages,..}) if messages.len()==2 && messages.iter().all(|m|m.status.as_deref()==Some("delivered")))
    );
    assert!(
        matches!(j.push(recall(&uid,true)).await.unwrap(),Some(Notice::Revisions{messages,..}) if messages.len()==3 && messages.iter().all(|m| m.recalled&&m.transfer.is_none()))
    );
    assert!(db.transfer("card").await.is_err());
    assert!(!db.get_message(&key, 2).await.unwrap().recalled);
    let doc = "e".repeat(32);
    let Some(Notice::Message { message: first, .. }) =
        j.push(incoming(42, doc.clone())).await.unwrap()
    else {
        panic!("first fragment");
    };
    let item = serde_json::from_value(serde_json::json!({
        "uid":"photo","classic_document":doc,"addr":addr,"packet":42,
        "file":{"id":302,"name":"图.png","size":7,"modified":0,"image":true},
        "stage":"waiting","done":0,"outgoing":false
    }))
    .unwrap();
    j.push(Event::Transfer { item }).await.unwrap();
    let last = || Event::Incoming {
        addr,
        id: 42,
        segment: 2,
        text: "尾部".into(),
        document: Some(doc.clone()),
    };
    let Some(Notice::Message { message: end, .. }) = j.push(last()).await.unwrap() else {
        panic!("last fragment");
    };
    assert!(j.push(last()).await.unwrap().is_none());
    assert_eq!(db.unread_total().await.unwrap(), 3);
    assert_eq!(db.threads().await.unwrap()[0].unread, 3);
    assert_eq!(db.mark_read(&key, first.id).await.unwrap(), 2);
    assert_eq!(db.unread_total().await.unwrap(), 1);
    assert_eq!(db.mark_read(&key, end.id).await.unwrap(), 1);
    assert_eq!(db.unread_total().await.unwrap(), 0);
    assert_eq!(db.mark_unread(&key).await.unwrap(), Some(first.id));
    assert_eq!(db.unread_total().await.unwrap(), 1);
    drop(j);
    db.close().await;
    let db = History::open(&path).await.unwrap();
    let thread = db.threads().await.unwrap().remove(0);
    assert_eq!((thread.unread, thread.first_unread), (1, Some(first.id)));
}

#[tokio::test]
async fn native_address_move_confirms_identity_preserves_refs_and_never_moves_outbox() {
    use utalk_storage::{Change, Error, Profile};
    let dir = tempfile::tempdir().unwrap();
    let db = History::open(&dir.path().join("move.db")).await.unwrap();
    let mut j = Journal::new(db.clone(), None);
    let uid = "d".repeat(32);
    let card = |a: &str| {
        let mut p = Peer::nwt_device(a.parse().unwrap());
        p.nwt_uid = Some(uid.clone());
        p.native_chat = true;
        p.native_profile = true;
        p.nwt_thread = true;
        p
    };
    let old = card("192.0.2.9:2425");
    let current = card("192.0.2.46:2425");
    let a = online(&mut j, old.clone()).await;
    let profile = |key: String, peer: Peer, alias: &str| Profile {
        key,
        peer,
        alias: alias.into(),
        category: "研发".into(),
        favorite: true,
        pinned: true,
    };
    db.save_profile(profile(a.clone(), old.clone(), "旧备注"))
        .await
        .unwrap();
    db.change(&a, Change::Mute { value: true }).await.unwrap();
    let msg = |p: &Peer, id| Event::Incoming {
        addr: p.addr,
        id,
        document: None,
        text: format!("消息{id}"),
        segment: 0,
    };
    let Some(Notice::Message { message: m, .. }) = j.push(msg(&old, 9)).await.unwrap() else {
        panic!()
    };
    db.change(
        &a,
        Change::Star {
            ids: vec![m.id],
            value: true,
        },
    )
    .await
    .unwrap();
    j.push(Event::Offline {
        addr: old.addr,
        last_seen: 1234,
    })
    .await
    .unwrap();
    let b = online(&mut j, current.clone()).await;
    j.push(msg(&current, 10)).await.unwrap();
    db.save_profile(profile(b.clone(), current.clone(), "新备注"))
        .await
        .unwrap();
    assert!(
        db.merge_native(old.addr, current.addr, &"c".repeat(32), Some(m.id), true)
            .await
            .is_err()
    );
    assert!(
        db.merge_native(old.addr, current.addr, &uid, None, true)
            .await
            .is_err()
    );
    db.enqueue_text(&a, &old, "暂存").await.unwrap();
    assert!(matches!(
        db.merge_native(old.addr, current.addr, &uid, Some(m.id), true)
            .await,
        Err(Error::PendingTexts)
    ));
    assert_eq!(db.queued_texts(&a).await.unwrap().len(), 1);
    assert!(db.queued_texts(&b).await.unwrap().is_empty());
    assert!(db.get_message(&a, m.id).await.unwrap().starred);
    db.cancel_text(&a, db.queued_texts(&a).await.unwrap()[0].id)
        .await
        .unwrap();
    let result = db
        .merge_native(old.addr, current.addr, &uid, Some(m.id), false)
        .await
        .unwrap();
    assert_eq!(result.unread, 2);
    assert!(result.muted);
    let profile = result.profile.unwrap();
    assert_eq!(profile.alias, "新备注");
    assert_eq!(profile.peer.addr, current.addr);
    assert_eq!(db.threads().await.unwrap().len(), 1);
    assert!(db.get_message(&b, m.id).await.unwrap().starred);
    assert!(db.get_message(&a, m.id).await.is_err());
    assert!(
        db.merge_native(old.addr, current.addr, &uid, Some(m.id), true)
            .await
            .is_err()
    );
}

// A separate process leaves both committed rows and an open transaction behind.
// Never run the child against an existing user database.
#[tokio::test]
async fn recover_large_history_after_abrupt_exit() {
    use sqlx::{Connection, SqliteConnection, sqlite::SqliteConnectOptions};
    use std::process::Command;
    use utalk_storage::{FileFilter, FileStatus};

    const CHILD: &str = "UTALK_TEST_SEED_AND_EXIT";
    const FILE: &str = "crash-fixture.sqlite3";
    if std::env::var_os(CHILD).is_some() {
        let path = std::env::current_dir().unwrap().join(FILE);
        std::fs::File::create_new(&path).unwrap();
        let _db = History::open(&path).await.unwrap();
        let mut conn = SqliteConnection::connect_with(&SqliteConnectOptions::new().filename(&path))
            .await
            .unwrap();
        let mut tx = conn.begin().await.unwrap();
        sqlx::query("INSERT INTO conversations(thread,peer_json) VALUES ('sample',?)")
            .bind(serde_json::to_string(&peer(2425)).unwrap())
            .execute(&mut *tx)
            .await
            .unwrap();
        sqlx::query(
            "WITH RECURSIVE seq(n) AS (
              SELECT 1 UNION ALL SELECT n+1 FROM seq WHERE n<10001)
            INSERT INTO message_rows(id,thread,packet,body,sent_at,status)
            SELECT n,'sample',cast(n AS TEXT),'记录-'||n,n,
              CASE WHEN n=10001 THEN 'pending' END FROM seq",
        )
        .execute(&mut *tx)
        .await
        .unwrap();
        for (id, uid, stage, retained) in [
            (9999, "partial", "failed", 512),
            (10000, "live", "transferring", 0),
        ] {
            let item = serde_json::json!({
              "uid":uid,"packet":id,"addr":peer(2425).addr,
              "file":{"id":1,"name":"资料.bin","modified":1,"image":false,"size":1024},
              "outgoing":false,"stage":stage,"paused":stage=="transferring","bps":0,
              "done":512,"retained":retained
            });
            sqlx::query("INSERT INTO attachment_json(message_id,uid,data) VALUES(?,?,?)")
                .bind(id)
                .bind(uid)
                .bind(item.to_string())
                .execute(&mut *tx)
                .await
                .unwrap();
        }
        tx.commit().await.unwrap();
        let mut tx = conn.begin().await.unwrap();
        sqlx::query("UPDATE messages SET body='未提交' WHERE id=5000")
            .execute(&mut *tx)
            .await
            .unwrap();
        std::process::exit(17);
    }
    let dir = tempfile::tempdir().unwrap();
    let status = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "recover_large_history_after_abrupt_exit"])
        .env(CHILD, "1")
        .current_dir(dir.path())
        .status()
        .unwrap();
    assert_eq!(status.code(), Some(17));
    let path = dir.path().join(FILE);
    let db = History::open(&path).await.unwrap();
    let last = db.threads().await.unwrap().pop().unwrap().last;
    assert_eq!(last.id, 10001);
    assert_eq!(last.status.as_deref(), Some("timeout"));
    assert_eq!(db.unread_total().await.unwrap(), 10000);
    let page = db.around("sample", 5000).await.unwrap();
    assert_eq!(page.messages[24].text, "记录-5000");
    db.mark_read("sample", 9900).await.unwrap();
    assert_eq!(db.unread_total().await.unwrap(), 100);
    let tasks = db
        .file_page(FileFilter {
            status: FileStatus::Interrupted,
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(tasks.len(), 2);
    assert!(tasks[0].item.interrupted && !tasks[0].item.paused);
    assert_eq!(tasks[0].item.stage, utalk_domain::Stage::Cancelled);
    assert_eq!(tasks[0].item.retained, 0);
    assert_eq!(tasks[1].item.retained, 512);
    db.close().await;
}
#[tokio::test]
async fn queued_files_are_private_atomic_bound_and_survive_a_restart() {
    use utalk_storage::outbox::Schedule;
    let d = tempfile::tempdir().unwrap();
    let file = d.path().join("private-name.txt");
    let snapshot = attachment(file);
    let path = d.path().join("history.db");
    let mut p = peer(2425);
    p.nwt_uid = Some("a".repeat(32));
    p.nwt_thread = true;
    p.native_chat = true;
    let key = utalk_storage::journal::peer_key(&p).unwrap();
    let db = History::open(&path).await.unwrap();
    db.schedule_files(
        &key,
        &p,
        std::slice::from_ref(&snapshot),
        Schedule::default(),
    )
    .await
    .unwrap();
    assert!(
        db.schedule_files(&key, &p, &vec![snapshot.clone(); 32], Schedule::default())
            .await
            .is_err()
    );
    let rows = db.outbox_rows(None).await.unwrap();
    assert_eq!(rows.len(), 1);
    let id = rows[0].id;
    assert!(!serde_json::to_string(&rows).unwrap().contains("path"));
    let backup = db.backup().await.unwrap();
    assert!(!String::from_utf8_lossy(&backup).contains("private-name"));
    assert!(db.restore(&backup).await.is_err());
    assert!(
        db.claim_scheduled(&key, &p, Some(id))
            .await
            .unwrap()
            .is_none()
    );
    assert!(db.claim_text(&key, &p).await.unwrap().is_none());
    assert!(
        db.schedule_text(
            &key,
            &p,
            "bad",
            Schedule {
                id: Some(id),
                ..Default::default()
            }
        )
        .await
        .is_err()
    );
    db.close().await;
    let db = History::open(&path).await.unwrap();
    let mut wrong = p.clone();
    wrong.addr.set_port(2025);
    assert!(db.pending_files(&key, &wrong, None).await.is_err());
    wrong = p.clone();
    wrong.changed = true;
    assert!(db.pending_files(&key, &wrong, None).await.is_err());
    assert_eq!(
        db.pending_files(&key, &p, None).await.unwrap(),
        vec![(id, snapshot)]
    );
    let (a, b) = tokio::join!(
        db.claim_attachment(&key, &p, id, "a", SubmissionMode::Automatic),
        db.claim_attachment(&key, &p, id, "b", SubmissionMode::Manual)
    );
    assert_ne!(a.unwrap(), b.unwrap());
    assert!(db.cancel_text(&key, id).await.is_err());
    db.close().await;
    let db = History::open(&path).await.unwrap();
    assert_eq!(db.outbox_rows(None).await.unwrap()[0].state, "unknown");
    assert!(
        db.pending_files(&key, &p, Some(id))
            .await
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
async fn only_confirmed_interruptions_rearm_automatic_attachments() {
    use utalk_domain::{Stage, Transfer};
    use utalk_storage::outbox::Schedule;
    let d = tempfile::tempdir().unwrap();
    let file = d.path().join("f");
    let snapshot = attachment(file);
    let db = History::open(&d.path().join("db")).await.unwrap();
    let mut j = Journal::new(db.clone(), None);
    let mut p = peer(2425);
    p.fingerprint = Some("b".repeat(64));
    let key = online(&mut j, p.clone()).await;
    for (manual, interrupted) in [(false, true), (true, true), (false, false)] {
        db.schedule_files(
            &key,
            &p,
            std::slice::from_ref(&snapshot),
            Schedule {
                manual,
                ..Default::default()
            },
        )
        .await
        .unwrap();
        let id = db.queued_texts(&key).await.unwrap()[0].id;
        if manual {
            assert!(db.pending_files(&key, &p, None).await.unwrap().is_empty());
        }
        for n in 1..=3 {
            let uid = format!("task-{id}-{n}");
            assert!(
                db.claim_attachment(
                    &key,
                    &p,
                    id,
                    &uid,
                    if manual {
                        SubmissionMode::Manual
                    } else {
                        SubmissionMode::Automatic
                    }
                )
                .await
                .unwrap()
            );
            let mut item:Transfer=serde_json::from_value(serde_json::json!({
             "uid":uid,"addr":p.addr,"packet":id*10+n,"file":{"id":1,"name":"f","size":3,"modified":0,"image":false},
             "stage":"waiting","done":0,"outgoing":true
          })).unwrap();
            j.push(Event::Transfer { item: item.clone() })
                .await
                .unwrap();
            item.stage = Stage::Cancelled;
            item.interrupted = interrupted;
            let Some(Notice::Transfer { item, .. }) =
                j.push(Event::Transfer { item }).await.unwrap()
            else {
                panic!("expected terminal notice");
            };
            assert_eq!(item.outbox_managed, interrupted && !manual);
            assert_eq!(
                db.transfer(&uid).await.unwrap().outbox_managed,
                item.outbox_managed
            );
            assert_eq!(
                serde_json::to_value(&item)
                    .unwrap()
                    .get("outbox_managed")
                    .is_some(),
                item.outbox_managed
            );
            let after = db.queued_texts(&key).await.unwrap();
            if !interrupted || manual {
                assert!(after.is_empty());
                break;
            }
            assert_eq!(after[0].state, if n < 3 { "waiting" } else { "failed" });
            assert_eq!(after[0].file.as_ref().unwrap().attempts, n);
        }
        assert!(db.pending_files(&key, &p, None).await.unwrap().is_empty());
        if !manual && interrupted {
            db.cancel_text(&key, id).await.unwrap();
        }
    }
}

/// Databases created before deadlines existed have an `outbox` table without
/// `expires`. Opening one must add the column and keep queued rows.
#[tokio::test]
async fn outbox_without_deadline_column_is_upgraded_in_place() {
    use sqlx::Connection;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("old-outbox.db");
    History::open(&path).await.unwrap().close().await;
    let opts = sqlx::sqlite::SqliteConnectOptions::new().filename(&path);
    let mut conn = sqlx::SqliteConnection::connect_with(&opts).await.unwrap();
    // Reconstruct the pre-deadline table exactly as the old schema created it.
    sqlx::raw_sql(
        "PRAGMA foreign_keys=OFF;
         DROP TRIGGER IF EXISTS trim_expired_outbox;
         DROP INDEX IF EXISTS outbox_deadlines;
         DROP INDEX IF EXISTS queued_for;
         DROP TABLE outbox;
         CREATE TABLE outbox (
          id INTEGER PRIMARY KEY AUTOINCREMENT,
          thread TEXT NOT NULL,
          identity TEXT NOT NULL,
          body TEXT NOT NULL,
          state TEXT NOT NULL DEFAULT 'waiting'
         );
         CREATE INDEX queued_for ON outbox(thread,identity,state,id);
         INSERT INTO outbox(thread,identity,body) VALUES('ipmsg:old','content:old','旧的待发文字');",
    )
    .execute(&mut conn)
    .await
    .unwrap();
    let column: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_info('outbox') WHERE name='expires')",
    )
    .fetch_one(&mut conn)
    .await
    .unwrap();
    assert!(!column);
    conn.close().await.unwrap();

    let db = History::open(&path).await.unwrap();
    let rows = db.queued_texts("ipmsg:old").await.unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].body, "旧的待发文字");
    assert_eq!(rows[0].state, "waiting");
    assert_eq!(rows[0].expires, None);
    db.close().await;
    let mut conn = sqlx::SqliteConnection::connect_with(&opts).await.unwrap();
    let index: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='index' AND name='outbox_deadlines')",
    )
    .fetch_one(&mut conn)
    .await
    .unwrap();
    assert!(index);
    conn.close().await.unwrap();
    // A second open must not try to add the column again.
    History::open(&path).await.unwrap().close().await;
}
