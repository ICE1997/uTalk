use std::{fs, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream, UdpSocket},
    sync::mpsc,
    time::timeout,
};
use utalk_core::{
    Charset, Config, Event, Handle, Peer, Stage, Transfer,
    rooms::{Book, new_id},
    secure::{self, Identity, Policy},
};
use utalk_protocol::{Body, Codec, IpMsg, Presence};
type Events = mpsc::UnboundedReceiver<Event>;
fn book() -> Book {
    Book {
        me: new_id(),
        ..Default::default()
    }
}
async fn launch(cfg: Config, book: Book, id: Identity, policy: Policy) -> (Handle, Events) {
    let (tx, rx) = mpsc::unbounded_channel();
    let h = secure::start(cfg, book, id, policy, move |e| {
        let _ = tx.send(e);
    })
    .await
    .unwrap();
    (h, rx)
}
async fn next<T>(rx: &mut Events, mut pick: impl FnMut(Event) -> Option<T>) -> T {
    timeout(Duration::from_secs(8), async {
        loop {
            let e = rx.recv().await.unwrap();
            if let Some(v) = pick(e) {
                return v;
            }
        }
    })
    .await
    .unwrap()
}
async fn peer(rx: &mut Events) -> Peer {
    next(rx, |e| match e {
        Event::Online { peer } => Some(peer),
        _ => None,
    })
    .await
}
async fn stage(rx: &mut Events, want: Stage) -> Transfer {
    next(rx, |e| match e {
        Event::Transfer { item } if item.stage == want => Some(item),
        _ => None,
    })
    .await
}

#[tokio::test]
async fn xx_text_receipts_and_multiframe_images_require_the_advertised_device() {
    let id = Identity::generate().unwrap();
    let (b, mut rb) = launch(
        Config::local("乙".into()),
        book(),
        id.clone(),
        Policy::default(),
    )
    .await;
    let mut cfg = Config::local("甲".into());
    cfg.targets.push(b.addr());
    let (a, mut ra) = launch(
        cfg,
        book(),
        Identity::generate().unwrap(),
        Policy::default(),
    )
    .await;
    a.discover().await.unwrap();
    let pa = peer(&mut rb).await;
    let pb = peer(&mut ra).await;
    assert_eq!(pb.fingerprint, Some(id.fingerprint()));
    assert!(pa.node.is_some());
    assert!(
        a.expecting(None)
            .send(b.addr(), "stale".into())
            .await
            .is_err()
    );
    let receipt = a.tracked_text_for(&pb, "私信".into(), None).await.unwrap();
    assert_eq!(
        next(&mut rb, |e| if let Event::Incoming { text, .. } = e {
            Some(text)
        } else {
            None
        })
        .await,
        "私信"
    );
    next(&mut ra, |e| {
        matches!(e, Event::Delivered { .. }).then_some(())
    })
    .await;
    receipt.await.unwrap();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("照片.png");
    let bytes: Vec<_> = (0..132599).map(|i| i as u8).collect();
    fs::write(&path, &bytes).unwrap();
    a.offer(b.addr(), pb.user.clone(), pb.host.clone(), path, true)
        .await
        .unwrap();
    let t = stage(&mut rb, Stage::Waiting).await;
    assert!(t.file.image);
    let mut legacy = TcpStream::connect(a.addr()).await.unwrap();
    let req = IpMsg::new(&pb.user, &pb.host)
        .unwrap()
        .encode(
            5,
            &Body::GetFile {
                packet: t.packet,
                file: t.file.id,
                offset: 0,
            },
            Charset::Utf8,
        )
        .unwrap();
    legacy.write_all(&req).await.unwrap();
    assert_eq!(
        timeout(Duration::from_secs(2), legacy.read(&mut [0; 1]))
            .await
            .unwrap()
            .unwrap_or(0),
        0
    );
    b.accept(t.uid, dir.path().into()).await.unwrap();
    let rx = stage(&mut rb, Stage::Completed).await;
    assert_eq!(fs::read(rx.path.unwrap()).unwrap(), bytes);
    a.set_policy(Policy {
        require_secure: false,
        trusted: vec![],
        blocked: vec![pb],
    })
    .await
    .unwrap();
    assert!(a.send(b.addr(), "blocked".into()).await.is_err());
    a.set_policy(Policy::default()).await.unwrap();
    a.discover().await.unwrap();
    assert_eq!(peer(&mut ra).await.fingerprint, Some(id.fingerprint()));
    b.stop().await.unwrap();
    a.stop().await.unwrap();
}
fn presence(codec: &IpMsg) -> Vec<u8> {
    codec
        .encode(
            42,
            &Body::Online {
                kind: Presence::Answer,
                nick: "hello".into(),
                group: "g".into(),
            },
            Charset::Gbk,
        )
        .unwrap()
}
#[tokio::test]
async fn verified_key_can_move_but_replacement_and_plaintext_are_quarantined() {
    let (a, mut ra) = launch(
        Config::local("A".into()),
        book(),
        Identity::generate().unwrap(),
        Policy::default(),
    )
    .await;
    let udp = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let codec = IpMsg::new("user", "other")
        .unwrap()
        .with_node(Some(new_id()))
        .unwrap();
    let announce = presence(&codec.clone().with_key([23; 32]));
    udp.send_to(&announce, a.addr()).await.unwrap();
    let known = peer(&mut ra).await;
    a.set_policy(Policy {
        require_secure: false,
        trusted: vec![known.clone()],
        blocked: vec![],
    })
    .await
    .unwrap();
    let moved = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    moved.send_to(&announce, a.addr()).await.unwrap();
    let now = peer(&mut ra).await;
    assert!(!now.changed);
    assert_ne!(known.addr, now.addr);
    for bytes in [presence(&codec.clone().with_key([3; 32])), presence(&codec)] {
        moved.send_to(&bytes, a.addr()).await.unwrap();
        let changed = peer(&mut ra).await;
        assert!(changed.changed);
        assert!(a.send(changed.addr, "blocked".into()).await.is_err());
    }
    let plain = codec
        .encode(
            43,
            &Body::Text {
                content: "skipped".into(),
                receipt: true,
            },
            Charset::Utf8,
        )
        .unwrap();
    moved.send_to(&plain, a.addr()).await.unwrap();
    assert!(
        timeout(Duration::from_millis(180), ra.recv())
            .await
            .is_err()
    );
    a.stop().await.unwrap();
}

// Windows can exclude different ephemeral ranges for TCP and UDP. Let
// either stack suggest the port, keeping both sockets bound through the test.
async fn loopback_pair() -> (UdpSocket, TcpListener) {
    for _ in 0..16 {
        let udp = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        if let Ok(tcp) = TcpListener::bind(udp.local_addr().unwrap()).await {
            return (udp, tcp);
        }
        let tcp = TcpListener::bind("127.0.0.1:0").await.unwrap();
        if let Ok(udp) = UdpSocket::bind(tcp.local_addr().unwrap()).await {
            return (udp, tcp);
        }
    }
    panic!("no shared loopback UDP/TCP port available")
}

#[tokio::test]
async fn failed_handshake_does_not_send_udp_content_or_accept_udp_ack() {
    let (a, mut ra) = launch(
        Config::local("A".into()),
        book(),
        Identity::generate().unwrap(),
        Policy::default(),
    )
    .await;
    let (udp, tcp) = loopback_pair().await;
    let codec = IpMsg::new("user", "other").unwrap().with_key([7; 32]);
    udp.send_to(&presence(&codec), a.addr()).await.unwrap();
    let p = peer(&mut ra).await;
    a.send(p.addr, "private".into()).await.unwrap();
    let id = next(&mut ra, |e| {
        if let Event::Outgoing { id, .. } = e {
            Some(id)
        } else {
            None
        }
    })
    .await;
    let (mut stream, _) = timeout(Duration::from_secs(3), tcp.accept())
        .await
        .unwrap()
        .unwrap();
    let mut magic = [0; 4];
    stream.read_exact(&mut magic).await.unwrap();
    assert_eq!(&magic, b"UT9\0");
    udp.send_to(
        &codec.encode(44, &Body::Ack(id), Charset::Gbk).unwrap(),
        a.addr(),
    )
    .await
    .unwrap();
    assert!(
        timeout(Duration::from_millis(900), udp.recv(&mut [0; 64]))
            .await
            .is_err()
    );
    drop(stream);
    let e = timeout(Duration::from_secs(3), ra.recv())
        .await
        .unwrap()
        .unwrap();
    assert!(matches!(e, Event::Timeout { .. }), "{e:?}");
    a.stop().await.unwrap();
}

#[tokio::test]
async fn secure_desktop_interoperates_with_legacy_in_both_directions_unless_strict() {
    let (tx, mut legacy_events) = mpsc::unbounded_channel();
    let legacy = utalk_core::start_with_files(Config::local("旧客户端".into()), move |e| {
        let _ = tx.send(e);
    })
    .await
    .unwrap();
    let mut cfg = Config::local("新版".into());
    cfg.targets.push(legacy.addr());
    let (modern, mut events) = launch(
        cfg,
        book(),
        Identity::generate().unwrap(),
        Policy::default(),
    )
    .await;
    modern.discover().await.unwrap();
    let peer_old = peer(&mut events).await;
    assert!(peer_old.fingerprint.is_none());
    assert!(peer(&mut legacy_events).await.fingerprint.is_none());
    modern.send(legacy.addr(), "发给旧版".into()).await.unwrap();
    next(&mut legacy_events, |e| {
        matches!(e, Event::Incoming { .. }).then_some(())
    })
    .await;
    next(&mut events, |e| {
        matches!(e, Event::Delivered { .. }).then_some(())
    })
    .await;
    legacy.send(modern.addr(), "旧版回复".into()).await.unwrap();
    next(&mut events, |e| {
        matches!(e, Event::Incoming { .. }).then_some(())
    })
    .await;
    next(&mut legacy_events, |e| {
        matches!(e, Event::Delivered { .. }).then_some(())
    })
    .await;
    let dir = tempfile::tempdir().unwrap();
    let f = dir.path().join("测试.txt");
    fs::write(&f, "普通文件").unwrap();
    modern
        .offer(legacy.addr(), peer_old.user, peer_old.host, f, false)
        .await
        .unwrap();
    let item = stage(&mut legacy_events, Stage::Waiting).await;
    legacy.accept(item.uid, dir.path().into()).await.unwrap();
    assert_eq!(
        fs::read_to_string(
            stage(&mut legacy_events, Stage::Completed)
                .await
                .path
                .unwrap()
        )
        .unwrap(),
        "普通文件"
    );
    stage(&mut events, Stage::Completed).await;
    modern
        .set_policy(Policy {
            require_secure: true,
            ..Default::default()
        })
        .await
        .unwrap();
    modern.discover().await.unwrap();
    next(&mut events, |e| {
        matches!(e, Event::Offline { .. }).then_some(())
    })
    .await;
    assert!(
        timeout(Duration::from_millis(150), events.recv())
            .await
            .is_err()
    );
    assert!(modern.send(legacy.addr(), "禁止".into()).await.is_err());
    modern.stop().await.unwrap();
    legacy.stop().await.unwrap();
}
#[tokio::test]
async fn folder_over_secure_channel_preserves_tree_and_never_merges() {
    let (b, mut rb) = launch(
        Config::local("乙".into()),
        book(),
        Identity::generate().unwrap(),
        Policy::default(),
    )
    .await;
    let mut cfg = Config::local("甲".into());
    cfg.targets.push(b.addr());
    let (a, mut ra) = launch(
        cfg,
        book(),
        Identity::generate().unwrap(),
        Policy::default(),
    )
    .await;
    a.discover().await.unwrap();
    let pb = peer(&mut ra).await;
    let pa = peer(&mut rb).await;
    assert!(pa.folders && pb.folders && pa.resume && pb.resume);
    let tmp = tempfile::tempdir().unwrap();
    let input = tmp.path().join("中文 & 测试");
    let dst = tmp.path().join("out");
    fs::create_dir_all(input.join("子目录/空")).unwrap();
    fs::create_dir_all(dst.join("中文 & 测试")).unwrap();
    fs::write(input.join("子目录/data"), vec![99; 160000]).unwrap();
    for i in 0..100 {
        fs::write(input.join(format!("zero-{i}")), []).unwrap();
    }
    let tree = utalk_core::Folder::inspect(input).await.unwrap();
    a.offer_folder_for(&pb, tree).await.unwrap();
    let offer = stage(&mut rb, Stage::Waiting).await;
    assert!(offer.folder && offer.path.is_none());
    assert_eq!(offer.file.size, 160000);
    b.accept(offer.uid, dst.clone()).await.unwrap();
    let saved = stage(&mut rb, Stage::Completed).await;
    let sent = stage(&mut ra, Stage::Completed).await;
    assert_eq!((sent.done, saved.done), (160000, 160000));
    let path = saved.path.unwrap();
    assert_eq!(path, dst.join("中文 & 测试 (1)"));
    assert_eq!(
        fs::read(path.join("子目录/data")).unwrap(),
        vec![99; 160000]
    );
    assert!(path.join("子目录/空").is_dir());
    assert!(path.join("zero-99").is_file());
    assert_eq!(fs::read_dir(dst.join("中文 & 测试")).unwrap().count(), 0);
    a.stop().await.unwrap();
    b.stop().await.unwrap();
}

fn roster(e: Event, version: u32, state: utalk_core::rooms::State) -> Option<()> {
    match e {
        Event::Space(u) => match *u {
            utalk_core::rooms::Update::Roster(s)
                if s.room.version == version && s.state == state =>
            {
                Some(())
            }
            _ => None,
        },
        _ => None,
    }
}

// A uTalk group folder goes to each member on its own, as a folder. A
// member without encryption cannot take one and is reported as failed.
#[tokio::test]
async fn a_utalk_group_folder_reaches_members_that_take_folders() {
    use utalk_core::rooms::{Edit, Post, State, Update};
    let (b_book, c_book) = (book(), book());
    let (b_id, c_id) = (b_book.me.clone(), c_book.me.clone());
    let (b, mut rb) = launch(
        Config::local("乙".into()),
        b_book,
        Identity::generate().unwrap(),
        Policy::default(),
    )
    .await;
    let (tx, mut rc) = mpsc::unbounded_channel();
    let c = utalk_core::rooms::start(Config::local("丙".into()), c_book, move |e| {
        let _ = tx.send(e);
    })
    .await
    .unwrap();
    let mut cfg = Config::local("甲".into());
    cfg.targets = vec![b.addr(), c.addr()];
    let (a, mut ra) = launch(
        cfg,
        book(),
        Identity::generate().unwrap(),
        Policy::default(),
    )
    .await;
    a.discover().await.unwrap();
    let grouped = |e| match e {
        Event::Online { peer } if peer.node.is_some() => Some(peer),
        _ => None,
    };
    let mut seen = [next(&mut ra, grouped).await, next(&mut ra, grouped).await];
    seen.sort_by_key(|p| p.fingerprint.is_none());
    assert!(seen[0].room_folders && !seen[1].room_folders);
    assert!(next(&mut rb, grouped).await.room_folders);
    next(&mut rc, grouped).await;

    let room = new_id();
    a.edit_room(Edit::Save {
        id: room.clone(),
        version: 0,
        name: "设计组".into(),
        members: vec![b_id.clone(), c_id.clone()],
        announcement: String::new(),
    })
    .await
    .unwrap();
    next(&mut rb, |e| roster(e, 1, State::Invited)).await;
    next(&mut rc, |e| roster(e, 1, State::Invited)).await;
    b.edit_room(Edit::Join { id: room.clone() }).await.unwrap();
    next(&mut rb, |e| roster(e, 2, State::Active)).await;
    c.edit_room(Edit::Join { id: room.clone() }).await.unwrap();
    for rx in [&mut ra, &mut rb, &mut rc] {
        next(rx, |e| roster(e, 3, State::Active)).await;
    }

    let tmp = tempfile::tempdir().unwrap();
    let input = tmp.path().join("设计资料");
    fs::create_dir_all(input.join("图/空")).unwrap();
    fs::write(input.join("图/a.png"), vec![7; 50000]).unwrap();
    fs::write(input.join("说明.txt"), "中文").unwrap();
    let tree = utalk_core::Folder::inspect(input).await.unwrap();
    let post = Post {
        room: room.clone(),
        version: 3,
        id: new_id(),
        text: "文件夹".into(),
        reply: None,
        mentions: vec![],
    };
    a.post_folder(post, tree).await.unwrap();
    let message = |e| match e {
        Event::Space(u) => match *u {
            Update::Message {
                text,
                details,
                file: Some(file),
                ..
            } => Some((text, details, file)),
            _ => None,
        },
        _ => None,
    };
    let (text, details, sent) = next(&mut ra, message).await;
    assert_eq!(text, "[文件夹] 设计资料");
    assert!(sent.folder && sent.outgoing);
    let status = |id: &str| {
        details
            .deliveries
            .iter()
            .find(|d| d.member.id == id)
            .unwrap()
            .status
            .clone()
    };
    assert_eq!(
        (status(&b_id), status(&c_id)),
        ("pending".into(), "failed".into())
    );

    let (text, _, offer) = next(&mut rb, message).await;
    assert_eq!(text, "[文件夹] 设计资料");
    assert!(offer.folder && !offer.outgoing);
    assert_eq!(offer.file.size, 50000 + "中文".len() as u64);
    let dst = tmp.path().join("收到");
    b.accept(offer.uid, dst.clone()).await.unwrap();
    let saved = stage(&mut rb, Stage::Completed).await;
    let path = saved.path.unwrap();
    assert_eq!(path, dst.join("设计资料"));
    assert_eq!(fs::read(path.join("图/a.png")).unwrap(), vec![7; 50000]);
    assert_eq!(fs::read_to_string(path.join("说明.txt")).unwrap(), "中文");
    assert!(path.join("图/空").is_dir());
    for h in [a, b, c] {
        h.stop().await.unwrap();
    }
}
