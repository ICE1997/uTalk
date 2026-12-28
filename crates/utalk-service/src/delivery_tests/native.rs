//! 两个仅内网通模式的引擎互相定向发现，不使用局域网、真实联系人或桌面数据库。
use super::*;
use std::{
    collections::HashSet,
    net::{Ipv4Addr, SocketAddrV4},
    path::{Path, PathBuf},
};
use utalk_core::{PORT, Transfer, start_native_only};
use utalk_storage::outbox::{Entry, QueuedInline};

const SENDER: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const RECEIVER: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const PNG: &[u8] = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR\0\0\0\x01\0\0\0\x01\x08\x04\0\0\0\xb5\x1c\x0c\x02\0\0\0\x0bIDATx\xdacd\xf8\x0f\0\x01\x05\x01\x01\x27\x18\xe3f\0\0\0\0IEND\xaeB\x60\x82";
const FILE: &[u8] = b"uTalk synthetic offline attachment";

struct Desktop(PathBuf);
impl DeliveryEvents for Desktop {
    fn policy(&self) -> Policy {
        Policy::default()
    }
    fn image_directory(&self) -> Option<PathBuf> {
        Some(self.0.clone())
    }
    fn notice(&self, notice: Notice) {
        Local.notice(notice);
    }
    fn changed(&self, _: &str) {}
}

fn address(last: u8) -> SocketAddrV4 {
    SocketAddrV4::new(Ipv4Addr::new(127, 0, 0, last), PORT)
}

async fn endpoint(me: &str, bind: u8, other: u8) -> (Handle, Events) {
    let (tx, rx) = mpsc::unbounded_channel();
    let cfg = Config {
        bind: address(bind),
        targets: vec![address(other)],
        nwt: true,
        ..Config::local(format!("回环{bind}"))
    };
    let book = Book {
        me: me.into(),
        ..Default::default()
    };
    let node = start_native_only(cfg, book, Policy::default(), move |event| {
        let _ = tx.send(event);
    })
    .await
    .unwrap();
    assert!(node.nwt_profiles() && !node.files_enabled());
    (node, rx)
}

async fn capabilities(events: &mut Events, device: &str) -> (Peer, Peer) {
    let mut discovery = None;
    loop {
        let event = events.recv().await.unwrap();
        let Event::Online { peer } = event else {
            panic!("握手期间收到意外事件 {event:?}")
        };
        assert_eq!(peer.nwt_uid.as_deref(), Some(device));
        assert!(peer.discovery_only);
        if peer.native_chat && peer.native_file_port.is_some() {
            return (discovery.expect("握手前应先发现设备"), peer);
        }
        if !peer.native_chat {
            discovery = Some(peer);
        }
    }
}

async fn queue_and_close(path: &Path, file: PathBuf) -> (String, Vec<i64>) {
    let db = History::open(path).await.unwrap();
    let (sender, mut outgoing) = endpoint(SENDER, 81, 82).await;
    let (receiver, mut incoming) = endpoint(RECEIVER, 82, 81).await;
    sender.discover().await.unwrap();
    let (discovery, peer) = capabilities(&mut outgoing, RECEIVER).await;
    let (_, author) = capabilities(&mut incoming, SENDER).await;
    let key = peer_key(&peer).unwrap();
    let mut journal = Journal::new(db.clone(), None);
    journal.push(Event::Online { peer }).await.unwrap();

    // 对端先发来一条真正的原生消息。回执到达后断开两个引擎，离线排队引用它。
    let ack = receiver
        .tracked_text_for(&author, "之前的问题".into(), None)
        .await
        .unwrap();
    ack.await.unwrap();
    let original = journal.push(outgoing.recv().await.unwrap()).await.unwrap();
    let Some(Notice::Message { message, .. }) = original else {
        panic!("缺少引用来源")
    };
    assert_eq!(message.text, "之前的问题");
    sender.stop().await.unwrap();
    receiver.stop().await.unwrap();
    journal.finish().await.unwrap();
    fs::write(&file, FILE).unwrap();
    let snapshot = prepare_choices(vec![file]).await.unwrap().pop().unwrap();
    let entries = [
        Entry::Text {
            text: "前一条".into(),
            reply: None,
        },
        Entry::Rich {
            parts: vec![
                QueuedInline::Text("图前".into()),
                QueuedInline::Png(PNG.to_vec()),
                QueuedInline::Text("图后".into()),
            ],
            reply: Some(message.id),
        },
        Entry::File(snapshot),
        Entry::Text {
            text: "后一条".into(),
            reply: None,
        },
    ];
    let ids = db
        .schedule_composition(&key, &discovery, &entries)
        .await
        .unwrap();
    db.close().await;
    (key, ids)
}

async fn assert_waiting(db: &History, key: &str, ids: &[i64]) {
    let rows = db.queued_texts(key).await.unwrap();
    assert_eq!(rows.iter().map(|r| r.id).collect::<Vec<_>>(), ids);
    assert!(rows.iter().all(|r| r.state == "waiting"));
}

async fn text(events: &mut Events, expected: &str, slot: u16) -> (u64, Option<String>) {
    let event = events.recv().await.unwrap();
    let Event::Incoming {
        text,
        id,
        document,
        segment,
        ..
    } = event
    else {
        panic!("应先收到 {expected}，实际为 {event:?}");
    };
    assert_eq!(text, expected);
    assert_eq!(segment, slot);
    (id, document)
}

async fn offer(events: &mut Events, image: bool) -> Transfer {
    let event = events.recv().await.unwrap();
    let Event::Transfer { item } = event else {
        panic!("缺少附件邀请 {event:?}")
    };
    assert_eq!(item.stage, Stage::Waiting);
    assert!(!item.outgoing);
    assert_eq!(item.file.image, image);
    item
}

async fn receive(receiver: &Handle, incoming: &mut Events, dir: PathBuf) {
    // 同一个原生图文使用同一文档号，PNG 占据中间的第 1 号位置。
    let first = text(incoming, "> 之前的问题\n图前", 0).await;
    let image = offer(incoming, true).await;
    assert!(first.1.is_some());
    assert_eq!(image.classic_document, first.1);
    assert_eq!(text(incoming, "图后", 2).await, first);
    let file = offer(incoming, false).await;
    assert_eq!(file.file.name, "sample.bin");
    text(incoming, "后一条", 0).await;

    fs::create_dir_all(&dir).unwrap();
    receiver
        .receive_image(image.uid, Some(SENDER.into()), dir.clone(), 1024)
        .await
        .unwrap();
    receiver.accept(file.uid, dir).await.unwrap();
    let mut saved = HashSet::new();
    while saved.len() < 2 {
        let event = incoming.recv().await.unwrap();
        let Event::Transfer { item } = event else {
            panic!("重复投递或接收异常 {event:?}")
        };
        match item.stage {
            Stage::Queued | Stage::Transferring => continue,
            Stage::Completed => {
                assert!(saved.insert(item.file.image));
                assert_eq!(
                    fs::read(item.path.unwrap()).unwrap(),
                    if item.file.image { PNG } else { FILE }
                );
            }
            _ => panic!("接收失败 {item:?}"),
        }
    }
}

#[tokio::test]
#[ignore = "requires loopback UDP 9011 and 9012 on 127.0.0.81 and 127.0.0.82"]
async fn native_composition_survives_restart_and_channel_recovery_without_replay() {
    tokio::time::timeout(Duration::from_secs(30), run())
        .await
        .unwrap();
}

async fn run() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("native.sqlite");
    let (key, ids) = queue_and_close(&path, tmp.path().join("sample.bin")).await;
    let db = History::open(&path).await.unwrap();
    let (sender, mut outgoing) = endpoint(SENDER, 81, 82).await;
    let (receiver, mut incoming) = endpoint(RECEIVER, 82, 81).await;
    sender.discover().await.unwrap();
    let (discovery, ready) = capabilities(&mut outgoing, RECEIVER).await;
    capabilities(&mut incoming, SENDER).await;
    assert_eq!(peer_key(&ready).unwrap(), key);
    let delivery = Delivery::start(
        db.clone(),
        sender.clone(),
        String::new(),
        Default::default(),
        Default::default(),
        Desktop(tmp.path().join("staged")),
    );

    // 旧会话误收到新地址或新设备的上线通知，也不允许认领原任务。
    let mut moved = ready.clone();
    moved.addr = address(83);
    let mut replaced = ready.clone();
    replaced.nwt_uid = Some("c".repeat(32));
    for partial in [moved, replaced, discovery] {
        online(&delivery, &key, &partial);
        delivery.text_committed(&key);
        delivery.idle().await;
        assert_waiting(&db, &key, &ids).await;
    }

    let mut text_only = ready.clone();
    text_only.native_file_port = None;
    text_only.native_info.folder_port = None;
    online(&delivery, &key, &text_only);
    delivery.idle().await;
    assert_waiting(&db, &key, &ids[1..]).await;
    text(&mut incoming, "前一条", 0).await;

    let mut journal = Journal::new(db.clone(), None);
    let mut notice = journal
        .push(Event::Online {
            peer: ready.clone(),
        })
        .await
        .unwrap()
        .unwrap();
    delivery.observe_mut(&mut notice);
    for _ in 0..5 {
        online(&delivery, &key, &ready);
    }
    delivery.idle().await;
    receive(&receiver, &mut incoming, tmp.path().join("received")).await;

    let mut completed = HashSet::new();
    let mut receipts = HashSet::new();
    while completed.len() < 2 || receipts.len() < 3 {
        let event = outgoing.recv().await.unwrap();
        match &event {
            Event::Delivered { id, .. } => {
                assert!(receipts.insert(*id));
            }
            Event::Transfer { item } if item.stage == Stage::Completed => {
                assert!(completed.insert(item.uid.clone()));
            }
            Event::Warning { .. } | Event::Timeout { .. } => panic!("{event:?}"),
            _ => {}
        }
        if let Some(mut notice) = journal.push(event).await.unwrap() {
            delivery.observe_mut(&mut notice);
        }
    }
    online(&delivery, &key, &ready);
    delivery.idle().await;
    assert!(db.queued_texts(&key).await.unwrap().is_empty());
    assert!(outgoing.try_recv().is_err());
    assert!(incoming.try_recv().is_err());
    delivery.shutdown().await;
    journal.finish().await.unwrap();
    sender.stop().await.unwrap();
    receiver.stop().await.unwrap();
    db.close().await;
}
