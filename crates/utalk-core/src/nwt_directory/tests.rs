use super::*;

#[tokio::test]
#[ignore = "requires loopback UDP 9012"]
async fn directory_loopback_roundtrip() {
    let a = Ipv4Addr::LOCALHOST;
    let b = Ipv4Addr::new(127, 0, 0, 2);
    let init = |ip, id: &str, name: &str| Settings {
        bind: ip,
        device: id.repeat(32).as_bytes().try_into().unwrap(),
        instance: id.repeat(16).as_bytes().try_into().unwrap(),
        name: name.into(),
        department: "总部/研发/平台".into(),
        port: 0,
    };
    let mut first = Worker::start(init(a, "a", "甲")).await.unwrap();
    let second = Worker::start(init(b, "b", "乙 & 二")).await.unwrap();
    let subnet = Ipv4Addr::new(127, 255, 255, 255);
    first.observe(b, &"b".repeat(32), subnet);
    second.observe(a, &"a".repeat(32), subnet);
    let result = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if let Ok(card) = first.next() {
                break card;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(result.ip, b);
    assert!(
        matches!(result.payload, Payload::Profile {name, department,chat:true,..} if name=="乙 & 二" && department=="总部/研发/平台")
    );
    assert!(first.reset());
    drop(first);
    Worker::start(init(a, "a", "甲")).await.unwrap();
}
#[tokio::test]
#[ignore = "requires loopback UDP 9011 and 9012"]
async fn directory_loopback_announcement_profile_then_chat() {
    tokio::time::timeout(Duration::from_secs(20), profile_then_chat())
        .await
        .unwrap();
}

async fn receive_event(worker: &mut Worker) -> Payload {
    loop {
        match worker.next() {
            Ok(event) => return event.payload,
            Err(mpsc::error::TryRecvError::Empty) => {
                tokio::time::sleep(Duration::from_millis(10)).await
            }
            Err(err) => panic!("{err}"),
        }
    }
}

async fn profile_then_chat() {
    use utalk_protocol::nwt as wire;

    let a = Ipv4Addr::LOCALHOST;
    let b = Ipv4Addr::new(127, 0, 0, 2);
    let subnet = Ipv4Addr::new(127, 255, 255, 255);
    let mut other = Worker::start(Settings {
        bind: b,
        device: [b'b'; 32],
        instance: [b'f'; 16],
        name: "林工".into(),
        department: "总部/开发/平台".into(),
        port: 0,
    })
    .await
    .unwrap();
    let announce = UdpSocket::bind((b, wire::PORT)).await.unwrap();
    let mut cfg = Config::local("甲".into());
    cfg.nwt = true;
    let (send, mut events) = mpsc::unbounded_channel();
    let handle = start_with_files(cfg, move |e| {
        let _ = send.send(e);
    })
    .await
    .unwrap();
    assert!(handle.nwt_profiles());
    let addr = Addr::new(b, handle.addr().port());
    let chat = UdpSocket::bind(addr).await.unwrap();
    handle.set_targets(vec![addr]).await.unwrap();
    let mut data = [0; wire::SIZE];
    let (_, local) = announce.recv_from(&mut data).await.unwrap();
    let uid = wire::device_id(&data[30..62]).unwrap();
    let mut reply = wire::encode(wire::Presence::Answer, subnet, &[b'b'; 32], &[b'f'; 16]);
    reply[280..].fill(0);
    announce.send_to(&reply, local).await.unwrap();
    other.observe(a, &uid, subnet);
    assert!(
        matches!(events.recv().await,Some(Event::Online{peer}) if peer.discovery_only && !peer.native_profile)
    );
    assert!(
        matches!(events.recv().await,Some(Event::Online{peer}) if peer.discovery_only && peer.native_profile && peer.native_chat && peer.nick=="林工" && peer.group=="总部/开发/平台")
    );
    // No IPMsg introduction or answer has arrived. All content travels over ENet.
    assert!(matches!(
        receive_event(&mut other).await,
        Payload::Profile { chat: true, .. }
    ));
    let selected = "b".repeat(32);
    assert!(
        handle
            .native_text(addr, "c".repeat(32), "wrong recipient".into(), None)
            .await
            .is_err()
    );
    assert!(
        handle
            .native_text(addr, selected.clone(), "a".repeat(4097), None)
            .await
            .is_err()
    );
    let body = "原生 & <消息> 🐈\n第二行";
    handle
        .native_text(addr, selected.clone(), body.into(), None)
        .await
        .unwrap();
    let Some(Event::Outgoing { id, text, .. }) = events.recv().await else {
        panic!()
    };
    assert_eq!(text, body);
    assert!(
        matches!(receive_event(&mut other).await,Payload::Message{message,text} if message==id && text==body)
    );
    // An IPMsg receipt with the same number must not confirm a native message.
    let forged = format!("1@shiyeline:123:u:pc:33:{id}\0");
    chat.send_to(forged.as_bytes(), handle.addr())
        .await
        .unwrap();
    other.ack(a, &uid, id + 1);
    assert!(
        tokio::time::timeout(Duration::from_millis(250), events.recv())
            .await
            .is_err()
    );
    other.ack(a, &uid, id);
    assert!(matches!(events.recv().await,Some(Event::Delivered{id:delivered,..}) if delivered==id));

    let number = u64::MAX - 1;
    for _ in 0..2 {
        other.message(a, &uid, number, "收到").unwrap();
    }
    assert!(
        matches!(events.recv().await,Some(Event::Incoming{id,text,..}) if id==number && text=="收到")
    );
    for _ in 0..2 {
        assert!(matches!(receive_event(&mut other).await,Payload::Ack{ack} if ack==number));
    }
    other.message(a, &uid, number, "新内容").unwrap();
    assert!(
        matches!(events.recv().await,Some(Event::Incoming{id,text,..}) if id==number && text=="新内容")
    );
    assert!(matches!(receive_event(&mut other).await,Payload::Ack{ack} if ack==number));
    let quote = Quote {
        packet: number,
        mine: false,
        excerpt: "新内容".into(),
        local: None,
    };
    handle
        .native_text(addr, selected, "好的".into(), Some(quote))
        .await
        .unwrap();
    let Some(Event::Reply {
        id: reply_id,
        outgoing: true,
        ..
    }) = events.recv().await
    else {
        panic!()
    };
    assert!(
        matches!(receive_event(&mut other).await,Payload::Message{message,text} if message==reply_id && text=="> 新内容\n好的")
    );
    // Do not send an IPMsg fallback after a missing ACK.
    assert!(matches!(events.recv().await,Some(Event::Timeout{id,..}) if id==reply_id));
    let mut buffer = [0; 8192];
    while let Ok((len, _)) = chat.try_recv_from(&mut buffer) {
        assert!(matches!(
            IpMsg::new("u", "pc")
                .unwrap()
                .decode(&buffer[..len])
                .unwrap()
                .body,
            Body::Online { .. }
        ));
    }
    handle
        .native_text(addr, "b".repeat(32), "互通切换".into(), None)
        .await
        .unwrap();
    let Some(Event::Outgoing { id: upgrade_id, .. }) = events.recv().await else {
        panic!()
    };
    assert!(
        matches!(receive_event(&mut other).await,Payload::Message{message,..} if message==upgrade_id)
    );
    let hello = format!("1@shiyeline:99:u:pc:3:user\0default\0{}\0", "B".repeat(32));
    chat.send_to(hello.as_bytes(), handle.addr()).await.unwrap();
    other.ack(a, &uid, upgrade_id);
    assert!(
        matches!(events.recv().await,Some(Event::Online{peer}) if !peer.discovery_only && peer.native_profile && peer.native_chat && peer.nick=="林工" && peer.group=="总部/开发/平台")
    );
    assert!(matches!(events.recv().await,Some(Event::Delivered{id,..}) if id==upgrade_id));
    handle
        .set_policy(secure::Policy {
            require_secure: true,
            ..Default::default()
        })
        .await
        .unwrap();
    assert!(!handle.nwt_profiles());
    let occupied = UdpSocket::bind((a, wire::TRANSPORT)).await.unwrap();
    handle.set_policy(secure::Policy::default()).await.unwrap();
    assert!(!handle.nwt_profiles());
    assert!(handle.nwt_enabled());
    drop(occupied);
    handle
        .set_policy(secure::Policy {
            require_secure: true,
            ..Default::default()
        })
        .await
        .unwrap();
    handle.set_policy(secure::Policy::default()).await.unwrap();
    assert!(handle.nwt_profiles());
    handle.stop().await.unwrap();
    assert!(!handle.nwt_profiles());
}
#[tokio::test]
#[ignore = "requires loopback UDP 9011 and 9012"]
async fn directory_loopback_files_and_images() {
    tokio::time::timeout(Duration::from_secs(15), native_files())
        .await
        .unwrap();
}

async fn transfer_event(events: &mut mpsc::UnboundedReceiver<Event>, stage: Stage) -> Transfer {
    loop {
        let event = events.recv().await.unwrap();
        if let Event::Transfer { item } = event {
            if item.stage == stage {
                return item;
            }
            assert!(
                matches!(item.stage, Stage::Transferring | Stage::Queued),
                "{item:?}"
            );
        }
    }
}

async fn native_files() {
    use super::super::nwt_streams as tcp;
    use md5::{Digest, Md5};
    use tokio::fs::File;
    let a = Ipv4Addr::LOCALHOST;
    let b = Ipv4Addr::new(127, 0, 0, 2);
    let subnet = Ipv4Addr::new(127, 255, 255, 255);
    let listener = TcpListener::bind((b, 0)).await.unwrap();
    let mut other = Worker::start(Settings {
        bind: b,
        device: [b'b'; 32],
        instance: [b'f'; 16],
        name: "测试".into(),
        department: "研发".into(),
        port: listener.local_addr().unwrap().port(),
    })
    .await
    .unwrap();
    let announce = UdpSocket::bind((b, wire::PORT)).await.unwrap();
    let mut cfg = Config::local("本机".into());
    cfg.nwt = true;
    let (tx, mut events) = mpsc::unbounded_channel();
    let handle = start_with_files(cfg, move |event| {
        let _ = tx.send(event);
    })
    .await
    .unwrap();
    let addr = Addr::new(b, handle.addr().port());
    let legacy = UdpSocket::bind(addr).await.unwrap();
    handle.set_targets(vec![addr]).await.unwrap();
    let mut data = [0; wire::SIZE];
    let (_, local) = announce.recv_from(&mut data).await.unwrap();
    let uid = wire::device_id(&data[30..62]).unwrap();
    let mut reply = wire::encode(wire::Presence::Answer, subnet, &[b'b'; 32], &[b'f'; 16]);
    reply[280..].fill(0);
    announce.send_to(&reply, local).await.unwrap();
    other.observe(a, &uid, subnet);
    let peer = loop {
        if let Some(Event::Online { peer }) = events.recv().await
            && peer.native_file_port.is_some()
        {
            break peer;
        }
    };
    assert!(peer.discovery_only);
    let Payload::Profile {
        port: Some(port), ..
    } = receive_event(&mut other).await
    else {
        panic!()
    };
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("会议资料 & 样图.png");
    let png=hex::decode("89504e470d0a1a0a0000000d4948445200000001000000010804000000b51c0c020000000b4944415478da6364f80f00010501012718e3660000000049454e44ae426082").unwrap();
    for image in [false, true] {
        let bytes = if image {
            png.clone()
        } else {
            vec![0x72; 140003]
        };
        let size = bytes.len() as u64;
        std::fs::write(&path, &bytes).unwrap();
        let mut wrong = peer.clone();
        wrong.nwt_uid = Some("d".repeat(32));
        assert!(handle.offer_for(&wrong, path.clone(), image).await.is_err());
        handle.offer_for(&peer, path.clone(), image).await.unwrap();
        let sent = transfer_event(&mut events, Stage::Waiting).await;
        let Payload::Offer(invitation) = receive_event(&mut other).await else {
            panic!()
        };
        let digest = image.then(|| <[u8; 16]>::from(Md5::digest(&bytes)));
        assert_eq!(invitation.digest, digest);
        assert_eq!(sent.packet, invitation.task);
        if image {
            other.ack(a, &uid, invitation.task)
        }
        // A mismatched file number must not consume the invitation.
        let dest = Addr::new(a, port);
        assert!(
            tcp::download(
                b,
                dest,
                dir.path(),
                invitation.fid + 1,
                invitation.size,
                digest,
                Default::default()
            )
            .await
            .is_err()
        );
        let download = tcp::download(
            b,
            dest,
            dir.path(),
            invitation.fid,
            invitation.size,
            digest,
            Default::default(),
        )
        .await
        .unwrap();
        assert_eq!(std::fs::read(&download.path).unwrap(), bytes);
        let done = transfer_event(&mut events, Stage::Completed).await;
        assert_eq!((done.done, done.uid), (size, sent.uid));

        let task = if image { 77 } else { 76 };
        let fid = u64::MAX - task;
        let offer = codec::Offer {
            task,
            fid,
            size,
            digest,
            name: r"C:\test\会议资料 & 样图.png".into(),
        };
        for _ in 0..2 {
            other
                .file(a, &uid, Some(task), codec::offer(&offer, 1))
                .unwrap();
        }
        let incoming = transfer_event(&mut events, Stage::Waiting).await;
        assert!(!incoming.outgoing);
        assert_eq!(incoming.file.image, image);
        if image {
            assert_eq!(incoming.file.size, 0);
            for _ in 0..2 {
                assert_eq!(receive_event(&mut other).await, Payload::Ack { ack: task })
            }
        } else {
            assert_eq!(incoming.file.name, "会议资料 & 样图.png")
        }
        assert!(
            tokio::time::timeout(Duration::from_millis(120), listener.accept())
                .await
                .is_err()
        );
        handle
            .accept(incoming.uid.clone(), dir.path().to_owned())
            .await
            .unwrap();
        if !image {
            assert_eq!(
                receive_event(&mut other).await,
                Payload::Operation {
                    task,
                    op: 2,
                    from_receiver: true
                }
            );
        }
        let (stream, number) = tcp::request(listener.accept().await.unwrap().0)
            .await
            .unwrap();
        assert_eq!(number, fid);
        let file = File::open(&path).await.unwrap();
        tcp::upload(
            stream,
            file,
            fid,
            size,
            sent.file.modified,
            Default::default(),
        )
        .await
        .unwrap();
        let done = transfer_event(&mut events, Stage::Completed).await;
        assert_eq!(done.uid, incoming.uid);
        assert_eq!(done.file.size, size);
        let saved = done.path.unwrap();
        assert_ne!(saved, path);
        assert_eq!(std::fs::read(saved).unwrap(), bytes);
    }
    let declined = codec::Offer {
        task: 88,
        fid: 89,
        size: 3,
        digest: None,
        name: "拒绝.txt".into(),
    };
    other
        .file(a, &uid, None, codec::offer(&declined, 1))
        .unwrap();
    let pending = transfer_event(&mut events, Stage::Waiting).await;
    handle.cancel(pending.uid).await.unwrap();
    transfer_event(&mut events, Stage::Rejected).await;
    assert_eq!(
        receive_event(&mut other).await,
        Payload::Operation {
            task: 88,
            op: 3,
            from_receiver: true
        }
    );
    handle.offer_for(&peer, path.clone(), false).await.unwrap();
    let waiting = transfer_event(&mut events, Stage::Waiting).await;
    let Payload::Offer(invitation) = receive_event(&mut other).await else {
        panic!()
    };
    other
        .file(a, &uid, None, codec::operation(invitation.task, true, 3))
        .unwrap();
    assert_eq!(
        transfer_event(&mut events, Stage::Rejected).await.uid,
        waiting.uid
    );
    handle.offer_for(&peer, path, false).await.unwrap();
    transfer_event(&mut events, Stage::Waiting).await;
    handle
        .set_policy(secure::Policy {
            require_secure: true,
            ..Default::default()
        })
        .await
        .unwrap();
    transfer_event(&mut events, Stage::Cancelled).await;
    assert!(secure::connect(b, Addr::new(a, port)).await.is_err());
    let mut data = [0; 8192];
    while let Ok((n, _)) = legacy.try_recv_from(&mut data) {
        assert!(matches!(
            IpMsg::new("u", "h")
                .unwrap()
                .decode(&data[..n])
                .unwrap()
                .body,
            Body::Online { .. }
        ));
    }
    handle.stop().await.unwrap();
}
