use super::*;

// 只绑定系统分配的回环端口。不启动工作线程，握手和租期由暂停的时钟驱动。
fn recovery_directory() -> Directory {
    let settings = Settings {
        diagnostics: Default::default(),
        bind: Ipv4Addr::LOCALHOST,
        device: [b'a'; 32],
        instance: [b'a'; 16],
        name: "恢复测试".into(),
        department: String::new(),
        port: 0,
    };
    Directory {
        host: Host::new(
            Socket::bind((settings.bind, 0)).unwrap(),
            HostSettings {
                peer_limit: SLOTS,
                channel_limit: 1,
                ..Default::default()
            },
        )
        .unwrap(),
        uid: "a".repeat(32),
        settings,
        hello: Default::default(),
        contacts: HashMap::new(),
        sessions: HashMap::new(),
        tx: mpsc::channel(1).0,
        next_sweep: Instant::now(),
    }
}

fn observed(address: u8, seen: Instant) -> Command {
    Command::Observe {
        ip: Ipv4Addr::new(127, 0, 0, address),
        uid: format!("{address:032x}"),
        subnet: Ipv4Addr::new(127, 255, 255, 255),
        seen,
    }
}

#[tokio::test(start_paused = true)]
async fn recovery_preserves_the_original_discovery_lease() {
    let mut directory = recovery_directory();
    let first = Instant::now();
    tokio::time::advance(TTL - Duration::from_secs(1)).await;
    directory.process(observed(2, first));
    directory.process(Command::Refresh);
    let ip = Ipv4Addr::new(127, 0, 0, 2);
    assert_eq!(directory.contacts[&ip].seen, first);
    tokio::time::advance(Duration::from_secs(2)).await;
    directory.sweep();
    assert!(directory.contacts.is_empty());
    directory.process(observed(2, first));
    assert!(directory.contacts.is_empty());
    directory.process(observed(2, Instant::now()));
    assert_eq!(directory.contacts[&ip].seen, Instant::now());
}

#[tokio::test(start_paused = true)]
async fn recovery_wakes_backoff_and_expired_handshakes_without_disturbing_live_files() {
    let mut directory = recovery_directory();
    let ip = |address| Ipv4Addr::new(127, 0, 0, address);
    let first = Instant::now();
    for address in 2..=6 {
        directory.process(observed(address, first));
        directory.contacts.get_mut(&ip(address)).unwrap().dial_at = None;
    }
    tokio::time::advance(Duration::from_secs(7)).await;
    let now = Instant::now();
    for (address, last) in [(2, first), (3, first), (4, now)] {
        let mut state = Session::default();
        if address == 3 {
            state.sent = true;
            state.chat = true;
            state.port = Some(6000);
            directory.contacts.get_mut(&ip(address)).unwrap().held = true;
        }
        directory.sessions.insert(
            ip(address),
            Connection {
                peer: PeerID(usize::from(address)),
                state,
                last,
                beat: last,
                since: last,
                heard: last,
                rtt: 0,
                loss: 0,
            },
        );
    }
    directory.contacts.get_mut(&ip(5)).unwrap().dial_at = Some(now + Duration::from_secs(30));
    directory.process(Command::Refresh);
    assert!(!directory.sessions.contains_key(&ip(2)));
    assert_eq!(directory.contacts[&ip(2)].dial_at, Some(now));
    assert!(directory.contacts[&ip(3)].held);
    assert!(directory.sessions[&ip(3)].state.chat);
    assert_eq!(directory.sessions[&ip(3)].state.port, Some(6000));
    assert!(directory.sessions.contains_key(&ip(4)));
    assert_eq!(directory.contacts[&ip(5)].dial_at, Some(now));
    assert_eq!(directory.contacts[&ip(6)].dial_at, None);
    assert!(directory.contacts.values().all(|c| c.seen == first));
}

// 旧版对端可能不发 1018 READY。宽限期过后，已收到握手的会话按经典版的做法完成，
// 没有握手的会话照旧超时。
#[tokio::test(start_paused = true)]
async fn handshake_without_ready_completes_after_the_grace_period() {
    let mut directory = recovery_directory();
    let (tx, mut rx) = mpsc::channel(8);
    directory.tx = tx;
    let ip = |address| Ipv4Addr::new(127, 0, 0, address);
    let first = Instant::now();
    for address in [2, 3] {
        directory.process(observed(address, first));
        directory.contacts.get_mut(&ip(address)).unwrap().dial_at = None;
        let mut state = Session::default();
        if address == 2 {
            let uid = format!("{address:032x}");
            let [card, _] = codec::hello(&uid, "旧版", "", 0);
            assert!(state.receive(&uid, card).unwrap().is_empty());
        }
        directory.sessions.insert(
            ip(address),
            Connection {
                peer: PeerID(usize::from(address)),
                state,
                last: first,
                beat: first,
                since: first,
                heard: first,
                rtt: 0,
                loss: 0,
            },
        );
    }
    tokio::time::advance(Duration::from_secs(5)).await;
    directory.sweep();
    assert!(rx.try_recv().is_err());
    tokio::time::advance(Duration::from_secs(2)).await;
    directory.sweep();
    let event = rx.try_recv().unwrap();
    assert_eq!(event.ip, ip(2));
    assert!(
        matches!(event.payload, Payload::Profile { ref name, chat: true, .. } if name == "旧版")
    );
    assert!(directory.sessions[&ip(2)].state.sent);
    assert_eq!(directory.contacts[&ip(2)].seen, Instant::now());
    assert!(!directory.sessions.contains_key(&ip(3)));
    directory.sweep();
    assert!(rx.try_recv().is_err());
}

// Lab report: an engine behind WSL NAT lost its 内网通 session about every
// 2.5 minutes. Discovery packets did not renew the lease, so the 110 s TTL
// closed a session ENet still kept alive. A connected ENet peer now renews
// it, and we send X_HEARTBEAT every 30 s.
#[tokio::test]
async fn a_connected_session_outlives_missed_discovery_and_sends_heartbeats() {
    let mut directory = recovery_directory();
    let (tx, mut events) = mpsc::channel(8);
    directory.tx = tx;
    let mut remote = Host::new(
        Socket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap(),
        HostSettings {
            peer_limit: 4,
            channel_limit: 1,
            ..Default::default()
        },
    )
    .unwrap();
    let target = remote.socket().local_addr().unwrap();
    let peer = directory.host.connect(target, 1, 0).unwrap().id();
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while !directory.host.peer(peer).connected() {
        assert!(std::time::Instant::now() < deadline, "ENet handshake");
        let _ = directory.host.service();
        let _ = remote.service();
        std::thread::sleep(Duration::from_millis(5));
    }
    let ip = Ipv4Addr::new(127, 0, 0, 2);
    let stale = Instant::now() - TTL - Duration::from_secs(1);
    directory.process(observed(2, Instant::now()));
    let contact = directory.contacts.get_mut(&ip).unwrap();
    contact.seen = stale;
    contact.dial_at = None;
    let mut state = Session::default();
    state.sent = true;
    directory.sessions.insert(
        ip,
        Connection {
            peer,
            state,
            last: stale,
            beat: stale,
            since: stale,
            heard: stale,
            rtt: 0,
            loss: 0,
        },
    );
    directory.sweep();
    assert!(directory.sessions.contains_key(&ip));
    assert!(directory.contacts[&ip].seen > stale);
    let event = events.try_recv().unwrap();
    assert_eq!((event.ip, event.payload), (ip, Payload::Heartbeat));
    // The heartbeat reaches the peer, written as Classic writes it.
    directory.host.flush();
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    let frame = loop {
        assert!(std::time::Instant::now() < deadline, "heartbeat");
        if let Ok(Some(EventNoRef::Receive { packet, .. })) =
            remote.service().map(|e| e.map(|e| e.no_ref()))
        {
            break packet.data().to_vec();
        }
        let _ = directory.host.service();
        std::thread::sleep(Duration::from_millis(5));
    };
    assert_eq!(frame, codec::heartbeat());
    // Within BEAT nothing more is sent. Idle use is unchanged.
    directory.sweep();
    assert!(events.try_recv().is_err());
    assert_eq!(directory.sessions[&ip].last, stale);

    // Without a live ENet peer the TTL still applies.
    directory.host.peer_mut(peer).reset();
    directory.contacts.get_mut(&ip).unwrap().seen = stale;
    directory.sweep();
    assert!(!directory.sessions.contains_key(&ip));
    assert!(directory.contacts.is_empty());
}

#[tokio::test]
#[ignore = "requires loopback UDP 9012"]
async fn directory_loopback_roundtrip() {
    let a = Ipv4Addr::LOCALHOST;
    let b = Ipv4Addr::new(127, 0, 0, 2);
    let init = |ip, id: &str, name: &str| Settings {
        diagnostics: Default::default(),
        bind: ip,
        device: id.repeat(32).as_bytes().try_into().unwrap(),
        instance: id.repeat(16).as_bytes().try_into().unwrap(),
        name: name.into(),
        department: "总部/研发/平台".into(),
        port: 0,
    };
    let settings = init(a, "a", "甲");
    let history = settings.diagnostics.clone();
    let mut first = Worker::start(settings).await.unwrap();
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
    // Lose the ENet session but keep the discovery observation on the first
    // endpoint. No new 9011 traffic is supplied to the initiating side.
    second.shutdown().await;
    assert_eq!(
        tokio::time::timeout(Duration::from_secs(4), receive_event(&mut first))
            .await
            .unwrap(),
        Payload::Lost
    );
    tokio::time::timeout(Duration::from_secs(5), async {
        while !history.entries().iter().any(|e| e.signal == Signal::Retry) {
            tokio::time::sleep(Duration::from_millis(30)).await;
        }
    })
    .await
    .unwrap();
    let second = Worker::start(init(b, "b", "乙恢复")).await.unwrap();
    // An observation on the second endpoint is required for identity binding.
    second.observe(a, &"a".repeat(32), subnet);
    let event = tokio::time::timeout(Duration::from_secs(7), receive_event(&mut first))
        .await
        .unwrap();
    assert!(matches!(event,Payload::Profile{name,..} if name=="乙恢复"));
    assert!(
        history
            .entries()
            .iter()
            .any(|e| e.signal == Signal::Reconnected)
    );
    assert!(first.reset());
    first.shutdown().await;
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
        diagnostics: Default::default(),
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
    let Some(Event::Online { peer }) = events.recv().await else {
        panic!()
    };
    assert!(
        peer.discovery_only
            && peer.native_profile
            && peer.native_chat
            && peer.nick == "林工"
            && peer.group == "总部/开发/平台"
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
    // No face library names this digest, so 内网通 gets the text 「[表情]」.
    let body = "原生 & <消息> 🐈\n第二行[表情:00000000000000000000000000000000]";
    let shown = "原生 & <消息> 🐈\n第二行[表情]";
    handle
        .native_text(addr, selected.clone(), body.into(), None)
        .await
        .unwrap();
    let Some(Event::Outgoing { id, text, .. }) = events.recv().await else {
        panic!()
    };
    assert_eq!(text, body);
    assert!(
        matches!(receive_event(&mut other).await,Payload::Message{message,parts,..} if message==id && parts==[codec::Part::Text(shown.into())])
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

    // 振屏 travels both ways on the message channel and is never recorded.
    handle.shake_for(&peer).await.unwrap();
    assert_eq!(receive_event(&mut other).await, Payload::Shake);
    other.send(a, &uid, None, false, codec::shake()).unwrap();
    assert!(matches!(events.recv().await,Some(Event::Shake{addr:from}) if from==addr));

    // The application receipt belongs to its sender and number regardless
    // of ordering. Duplicate receipts cannot complete a different pending send.
    let mut sent = Vec::new();
    for body in ["一", "二", "三"] {
        handle
            .native_text(addr, selected.clone(), body.into(), None)
            .await
            .unwrap();
        let Some(Event::Outgoing { id, .. }) = events.recv().await else {
            panic!()
        };
        assert!(
            matches!(receive_event(&mut other).await,Payload::Message{message,..} if message==id)
        );
        sent.push(id);
    }
    for i in [2, 2, 0, 1, 0] {
        other.ack(a, &uid, sent[i]);
    }
    for i in [2, 0, 1] {
        assert!(matches!(events.recv().await,Some(Event::Delivered{id,..}) if id==sent[i]));
    }

    let number = u64::MAX - 1;
    let bytes = codec::message(number, serde_json::json!({"txt":{"t":"normal","v":"收到"}}));
    for _ in 0..2 {
        other
            .send(a, &uid, Some(number), false, bytes.clone())
            .unwrap();
    }
    assert!(
        matches!(events.recv().await,Some(Event::Incoming{id,text,..}) if id==number && text=="收到")
    );
    for _ in 0..2 {
        assert!(matches!(receive_event(&mut other).await,Payload::Ack{ack} if ack==number));
    }
    other.message(a, &uid, number, "新内容", None).unwrap();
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
    let receipt = handle
        .tracked_text_for(&peer, "好的".into(), Some(quote))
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
        matches!(receive_event(&mut other).await,Payload::Message{message,parts,..} if message==reply_id && parts==[codec::Part::Text("> 新内容\n好的".into())])
    );
    // Do not send an IPMsg fallback after a missing ACK.
    assert!(matches!(events.recv().await,Some(Event::Timeout{id,..}) if id==reply_id));
    assert!(receipt.await.is_err());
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
    // A native department removal must survive a subsequent legacy profile.
    let update = codec::hello(&"b".repeat(32), "林工", "", 0);
    other.send(a, &uid, None, false, update[0].clone()).unwrap();
    assert!(
        matches!(events.recv().await,Some(Event::Online{peer}) if peer.group.is_empty() && peer.native_chat)
    );
    chat.send_to(hello.as_bytes(), handle.addr()).await.unwrap();
    chat.send_to(b"1@shiyeline:100:u:pc:2:\0", handle.addr())
        .await
        .unwrap();
    assert!(
        matches!(events.recv().await,Some(Event::Online{peer}) if peer.discovery_only && peer.native_chat && peer.group.is_empty())
    );
    other.message(a, &uid, 355, "互通关闭后", None).unwrap();
    assert!(matches!(
        events.recv().await,
        Some(Event::Incoming { id: 355, .. })
    ));
    assert_eq!(receive_event(&mut other).await, Payload::Ack { ack: 355 });
    let report = handle.diagnostics().await.unwrap();
    assert_eq!((report.devices, report.chat, report.file_peers), (1, 1, 0));
    assert!(report.events.iter().any(|e| e.signal == Signal::NativeOnly));
    let json = serde_json::to_string(&report).unwrap();
    for value in ["林工", "127.0.0.2", "互通关闭后", &uid, "总部"] {
        assert!(!json.contains(value))
    }
    handle.set_targets(vec![]).await.unwrap();
    assert!(matches!(events.recv().await,Some(Event::Offline{addr:a, ..}) if a==addr));
    assert!(
        handle
            .native_text(addr, "b".repeat(32), "范围外".into(), None)
            .await
            .is_err()
    );
    assert_eq!(handle.diagnostics().await.unwrap().devices, 0);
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
    tokio::time::timeout(Duration::from_secs(40), native_files(false))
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

#[tokio::test]
#[ignore = "requires loopback UDP 9011/9012 and UDP/TCP 2425"]
async fn directory_loopback_standalone_without_ipmsg() {
    tokio::time::timeout(Duration::from_secs(40), native_files(true))
        .await
        .unwrap();
}

// Send one complete Classic block and disconnect before the second block.
// Construct the wire bytes independently of uTalk's uploader.
async fn interrupted_single_file(listener: &TcpListener, fid: u64, bytes: &[u8], modified: u64) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let (mut socket, requested) =
        crate::classic::streams::request(listener.accept().await.unwrap().0)
            .await
            .unwrap();
    assert_eq!(requested, fid);
    let mut hello = [0; 108];
    hello[..12].copy_from_slice(&[0, 0, 0, 108, 0, 0, 0, 1, 0, 0, 0, 2]);
    hello[52..60].copy_from_slice(&fid.to_be_bytes());
    hello[60..68].copy_from_slice(&(bytes.len() as u64).to_be_bytes());
    hello[68..76].copy_from_slice(&modified.to_be_bytes());
    socket.write_all(&hello).await.unwrap();
    let mut request = [0; 108];
    socket.read_exact(&mut request).await.unwrap();
    assert_eq!(request[11], 3);
    assert_eq!(&request[60..68], &[0; 8]);
    let mut block = vec![0; 100 + 32768];
    block[..12].copy_from_slice(&[0, 0, 128, 100, 0, 0, 0, 1, 0, 0, 0, 4]);
    block[52..68].copy_from_slice(&hello[52..68]);
    block[76..80].copy_from_slice(&32768u32.to_be_bytes());
    block[100..].copy_from_slice(&bytes[..32768]);
    socket.write_all(&block).await.unwrap();
    socket.shutdown().await.unwrap();
}

async fn native_files(standalone: bool) {
    use crate::classic::streams as tcp;
    use md5::{Digest, Md5};
    use tokio::fs::File;
    let a = Ipv4Addr::LOCALHOST;
    let b = Ipv4Addr::new(127, 0, 0, 2);
    let subnet = Ipv4Addr::new(127, 255, 255, 255);
    let listener = TcpListener::bind((b, 0)).await.unwrap();
    let mut other = Worker::start(Settings {
        diagnostics: Default::default(),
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
    let emit = move |event| {
        let _ = tx.send(event);
    };
    // Hold both sockets on the local address for the entire native-only run.
    let _occupied = if standalone {
        cfg.bind = Addr::new(a, PORT);
        Some((
            UdpSocket::bind(cfg.bind).await.unwrap(),
            TcpListener::bind(cfg.bind).await.unwrap(),
        ))
    } else {
        None
    };
    let handle = if standalone {
        let book = || rooms::Book {
            me: rooms::new_id(),
            ..Default::default()
        };
        assert!(
            start_native_only(
                cfg.clone(),
                book(),
                secure::Policy {
                    require_secure: true,
                    ..Default::default()
                },
                |_| {}
            )
            .await
            .is_err()
        );
        start_native_only(cfg, book(), Default::default(), emit)
            .await
            .unwrap()
    } else {
        start_with_files(cfg, emit).await.unwrap()
    };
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
    // A caller cannot choose a file ID, supply an arbitrary port, or pull
    // bytes without a valid photo in this device's live profile.
    assert!(handle.native_avatar(addr, &"b".repeat(32)).await.is_err());
    assert!(handle.native_avatar(addr, &"c".repeat(32)).await.is_err());
    assert!(
        tokio::time::timeout(Duration::from_millis(100), listener.accept())
            .await
            .is_err()
    );
    // Duplicate announcements on another adapter must not displace a live session.
    let secondary = Ipv4Addr::new(127, 0, 0, 3);
    let secondary_announcement = UdpSocket::bind((secondary, wire::PORT)).await.unwrap();
    handle
        .set_targets(vec![addr, Addr::new(secondary, addr.port())])
        .await
        .unwrap();
    secondary_announcement.send_to(&reply, local).await.unwrap();
    announce.send_to(&reply, local).await.unwrap();
    assert!(
        tokio::time::timeout(Duration::from_millis(180), events.recv())
            .await
            .is_err()
    );
    let status = handle.diagnostics().await.unwrap();
    assert_eq!(
        (
            status.devices,
            status.profiles,
            status.chat,
            status.file_peers
        ),
        (1, 1, 1, 1)
    );
    let Payload::Profile {
        port: Some(port), ..
    } = receive_event(&mut other).await
    else {
        panic!()
    };
    if standalone {
        assert!(status.native_only && status.files && !handle.files_enabled());
        let receipt = handle
            .tracked_text_for(&peer, "原生双向验证".into(), None)
            .await
            .unwrap();
        let Some(Event::Outgoing { id, .. }) = events.recv().await else {
            panic!()
        };
        assert!(
            matches!(receive_event(&mut other).await,Payload::Message{message,..} if message==id)
        );
        other.ack(a, &uid, id);
        assert!(matches!(events.recv().await, Some(Event::Delivered { .. })));
        receipt.await.unwrap();
        let item = handle
            .batch_text_for(&peer, "原生双向验证".into())
            .await
            .unwrap();
        let Some(Event::Outgoing { id, batch_item, .. }) = events.recv().await else {
            panic!()
        };
        assert_eq!(batch_item, Some(item));
        assert!(
            matches!(receive_event(&mut other).await,Payload::Message{message,..} if message==id)
        );
        other.ack(a, &uid, id);
        assert!(matches!(events.recv().await, Some(Event::Delivered { .. })));
        other.message(a, &uid, 42, "收到", None).unwrap();
        assert!(matches!(events.recv().await,Some(Event::Incoming{text,..}) if text=="收到"));
        assert_eq!(receive_event(&mut other).await, Payload::Ack { ack: 42 });
    }
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("会议资料 & 样图.png");
    let png=hex::decode("89504e470d0a1a0a0000000d4948445200000001000000010804000000b51c0c020000000b4944415478da6364f80f00010501012718e3660000000049454e44ae426082").unwrap();
    for image in [false, true] {
        let bytes = if image {
            png.clone()
        } else {
            vec![0x72; 16 * 1024 * 1024 + 37]
        };
        let size = bytes.len() as u64;
        std::fs::write(&path, &bytes).unwrap();
        let mut wrong = peer.clone();
        wrong.nwt_uid = Some("d".repeat(32));
        assert!(handle.offer_for(&wrong, path.clone(), image).await.is_err());
        let queued = if !image && standalone {
            let checked = crate::CheckedOffer::inspect(&path).await.unwrap();
            let uid = checked.uid();
            checked.submit(&handle, &peer).await.unwrap();
            Some(uid)
        } else {
            handle.offer_for(&peer, path.clone(), image).await.unwrap();
            None
        };
        let sent = transfer_event(&mut events, Stage::Waiting).await;
        if let Some(uid) = queued {
            assert_eq!(sent.uid, uid);
        }
        // Adding another destination must not cancel an existing native invitation.
        handle
            .set_targets(vec![
                addr,
                Addr::new(Ipv4Addr::new(127, 0, 0, 3), addr.port()),
            ])
            .await
            .unwrap();
        handle.set_targets(vec![addr]).await.unwrap();
        let invitation = match receive_event(&mut other).await {
            Payload::Offer(offer) if !image => offer,
            Payload::Message { message, parts, .. } if image && message == sent.packet => {
                let [codec::Part::Image(offer)] = parts.as_slice() else {
                    panic!()
                };
                offer.clone()
            }
            unexpected => panic!("{unexpected:?}"),
        };
        let digest = image.then(|| <[u8; 16]>::from(Md5::digest(&bytes)));
        assert_eq!(invitation.digest, digest);
        assert_eq!(sent.packet, invitation.task);
        if image {
            other.ack(a, &uid, invitation.task);
            other.ack(a, &uid, invitation.task);
            let acked = transfer_event(&mut events, Stage::Waiting).await;
            assert!(acked.image_acknowledged && acked.uid == sent.uid && acked.done == 0);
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
        if !image {
            // Classic retries with a new task and file ID. The receiver must
            // release the first task without discarding its checkpoint.
            let first = codec::Offer {
                task: 75,
                fid: 18631,
                ..offer.clone()
            };
            other
                .file(
                    a,
                    &uid,
                    Some(first.task),
                    codec::offer(&first, sent.file.modified),
                )
                .unwrap();
            let pending = transfer_event(&mut events, Stage::Waiting).await;
            handle
                .accept(pending.uid.clone(), dir.path().to_owned())
                .await
                .unwrap();
            assert_eq!(
                receive_event(&mut other).await,
                Payload::Operation {
                    task: first.task,
                    op: 2,
                    from_receiver: true
                }
            );
            interrupted_single_file(&listener, first.fid, &bytes, sent.file.modified).await;
            let failed = transfer_event(&mut events, Stage::Failed).await;
            assert_eq!(failed.uid, pending.uid);
            assert_eq!(failed.retained, 32768);
            assert_eq!(
                receive_event(&mut other).await,
                Payload::Operation {
                    task: first.task,
                    op: 1,
                    from_receiver: true
                }
            );
        }
        for _ in 0..2 {
            other
                .file(
                    a,
                    &uid,
                    Some(task),
                    codec::offer(&offer, sent.file.modified),
                )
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
        let auto = |scope: String| {
            handle.receive_image(
                incoming.uid.clone(),
                Some(scope),
                dir.path().to_owned(),
                1024,
            )
        };
        assert!(auto("wrong".into()).await.is_err());
        if image {
            auto("b".repeat(32)).await.unwrap()
        } else {
            assert!(auto("b".repeat(32)).await.is_err());
            handle
                .accept(incoming.uid.clone(), dir.path().to_owned())
                .await
                .unwrap();
        }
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
        assert_eq!(done.resumed, if image { 0 } else { 32768 - 4096 });
        assert_eq!(done.retained, 0);
        assert_eq!(done.file.size, size);
        let saved = done.path.unwrap();
        assert_ne!(saved, path);
        assert_eq!(std::fs::read(&saved).unwrap(), bytes);
        if image {
            let again = codec::Offer {
                task: 78,
                fid: 78345,
                ..offer.clone()
            };
            other
                .file(a, &uid, Some(78), codec::offer(&again, sent.file.modified))
                .unwrap();
            let card = transfer_event(&mut events, Stage::Waiting).await;
            assert_eq!(receive_event(&mut other).await, Payload::Ack { ack: 78 });
            handle
                .receive_image(card.uid, Some("b".repeat(32)), dir.path().to_owned(), 1024)
                .await
                .unwrap();
            let reused = transfer_event(&mut events, Stage::Completed).await;
            assert_eq!(reused.path.as_ref(), Some(&saved));
        }
    }
    // Multiple fragments are admitted as one message. A retransmission while
    // both images are still waiting must not add rows or acknowledge each part.
    for _ in 0..2 {
        other.file(a, &uid, None, codec::mixed_fixture(87)).unwrap();
    }
    let mut images = Vec::new();
    for (i, expected) in ["第一张", "第二张", "结束"].iter().enumerate() {
        assert!(
            matches!(events.recv().await,Some(Event::Incoming{id:87,text,..}) if text==*expected)
        );
        if i < 2 {
            let item = transfer_event(&mut events, Stage::Waiting).await;
            assert_eq!(item.file.id, 7401 + i as u32);
            assert!(item.file.image);
            images.push(item.uid);
        }
    }
    for _ in 0..2 {
        assert_eq!(receive_event(&mut other).await, Payload::Ack { ack: 87 });
    }
    // A second message cannot partially display while reusing active file IDs.
    other.file(a, &uid, None, codec::mixed_fixture(86)).unwrap();
    other.message(a, &uid, 85, "第三条", None).unwrap();
    assert!(matches!(events.recv().await,Some(Event::Incoming{id:85,text,..}) if text=="第三条"));
    assert_eq!(receive_event(&mut other).await, Payload::Ack { ack: 85 });
    for uid in images {
        handle.cancel(uid).await.unwrap();
        transfer_event(&mut events, Stage::Rejected).await;
    }
    let log = handle.diagnostics().await.unwrap().events;
    assert!(log.iter().any(|e| e.signal == Signal::DuplicateMessage));
    assert!(log.iter().any(|e| e.signal == Signal::MessageDeferred));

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
    let report = handle.diagnostics().await.unwrap();
    assert!(report.files && report.file_peers == 1);
    assert_eq!(
        report
            .events
            .iter()
            .filter(|e| e.signal == Signal::FileCompleted)
            .map(|e| e.count)
            .sum::<u32>(),
        5
    );
    assert!(!serde_json::to_string(&report).unwrap().contains("会议资料"));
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
    if standalone {
        handle.stop().await.unwrap();
        assert!(
            tokio::time::timeout(Duration::from_millis(150), legacy.recv_from(&mut data))
                .await
                .is_err()
        );
        return;
    }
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

#[tokio::test]
#[ignore = "requires loopback UDP 9011 and 9012"]
async fn directory_loopback_native_ports_retry_in_place() {
    let ip = Ipv4Addr::LOCALHOST;
    let discovery = UdpSocket::bind((ip, wire::PORT)).await.unwrap();
    let service = UdpSocket::bind((ip, wire::TRANSPORT)).await.unwrap();
    let mut cfg = Config::local("恢复测试".into());
    cfg.nwt = true;
    let h = start_with_files(cfg, |_| {}).await.unwrap();
    let initial = h.addr();
    let report = h.diagnostics().await.unwrap();
    assert!(!report.discovery && !report.sessions && report.retry_seconds.is_some());
    drop(discovery);
    h.set_discovery(vec![], "恢复测试".into()).await.unwrap();
    let report = h.diagnostics().await.unwrap();
    assert!(report.discovery && !report.sessions && report.retry_seconds.is_some());
    drop(service);
    tokio::time::timeout(Duration::from_secs(14), async {
        while !h.nwt_profiles() {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .unwrap();
    let report = h.diagnostics().await.unwrap();
    assert_eq!(h.addr(), initial);
    assert!(h.files_enabled() && report.files && report.sessions && report.retry_seconds.is_none());
    for expected in [
        Signal::DiscoveryUnavailable,
        Signal::SessionUnavailable,
        Signal::ListenerRestored,
    ] {
        assert!(report.events.iter().any(|e| e.signal == expected))
    }
    h.set_policy(secure::Policy {
        require_secure: true,
        ..Default::default()
    })
    .await
    .unwrap();
    h.discover().await.unwrap();
    let report = h.diagnostics().await.unwrap();
    assert!(
        report.secure_only
            && !report.sessions
            && !report.discovery
            && report.retry_seconds.is_none()
    );
    h.stop().await.unwrap();
}

#[test]
fn passing_network_errors_keep_the_native_service() {
    use std::io::{Error, ErrorKind};
    for kind in [
        ErrorKind::ConnectionReset,
        ErrorKind::HostUnreachable,
        ErrorKind::NetworkUnreachable,
        ErrorKind::NetworkDown,
        ErrorKind::AddrNotAvailable,
    ] {
        assert!(transient(&Error::from(kind)), "{kind:?}");
    }
    // A LAN address that stopped answering (macOS EHOSTDOWN) and a full
    // buffer during a Wi-Fi change must not end the service either.
    #[cfg(target_os = "macos")]
    for code in [64, 55] {
        assert!(transient(&Error::from_raw_os_error(code)), "{code}");
    }
    assert!(!transient(&Error::from(ErrorKind::InvalidInput)));
    assert!(!transient(&Error::from(ErrorKind::PermissionDenied)));
}

#[test]
fn worker_exit_reason_reaches_the_warning() {
    let (requests, _rx) = pipe::sync_channel(1);
    let (_tx, answers) = mpsc::channel(1);
    let worker = Worker {
        requests,
        answers,
        active: Arc::new(AtomicBool::new(true)),
        thread: None,
        exit: Arc::new(Mutex::new(None)),
    };
    assert_eq!(worker.exit_reason(), "工作线程异常终止");
    *worker.exit.lock().unwrap() = Some("UDP 9012 收发失败：x".into());
    assert_eq!(worker.exit_reason(), "UDP 9012 收发失败：x");
}

#[test]
fn oversized_datagrams_keep_the_native_service() {
    #[cfg(windows)]
    let code = 10040;
    #[cfg(target_os = "macos")]
    let code = 40;
    #[cfg(target_os = "linux")]
    let code = 90;
    assert!(datagram_dropped(&io::Error::from_raw_os_error(code)));
}

/// The peer loses its end without a word, e.g. a network drop or a restart,
/// and dials again. Swap in its new session at once: no loss is reported and
/// no timeout is waited for.
#[tokio::test]
#[ignore = "requires loopback UDP 9012"]
async fn directory_loopback_peer_redial_replaces_a_ready_session() {
    let a = Ipv4Addr::LOCALHOST;
    let b = Ipv4Addr::new(127, 0, 0, 2);
    let init = |ip, id: &str, name: &str| Settings {
        diagnostics: Default::default(),
        bind: ip,
        device: id.repeat(32).as_bytes().try_into().unwrap(),
        instance: id.repeat(16).as_bytes().try_into().unwrap(),
        name: name.into(),
        department: "总部".into(),
        port: 0,
    };
    let mut first = Worker::start(init(a, "a", "甲")).await.unwrap();
    let second = Worker::start(init(b, "b", "乙")).await.unwrap();
    let subnet = Ipv4Addr::new(127, 255, 255, 255);
    first.observe(b, &"b".repeat(32), subnet);
    second.observe(a, &"a".repeat(32), subnet);
    ready(&mut first, "first").await;
    // Drop every session silently: the first endpoint still holds a ready one.
    assert!(second.reset());
    // Hold ENet's freed slots (both dials of the first handshake) with dials
    // nobody answers, so the redial gets a new one, as on a real network: on
    // loopback a reused slot lets the stale session's packets reach it.
    for (last, id) in [(3, "c"), (4, "d")] {
        second.observe(Ipv4Addr::new(127, 0, 0, last), &id.repeat(32), subnet);
    }
    tokio::time::sleep(Duration::from_millis(300)).await;
    second.observe(a, &"a".repeat(32), subnet);
    // Before the fix the redial was refused until the stale session timed out.
    ready(&mut first, "redial").await;
    first.shutdown().await;
    second.shutdown().await;
}

/// The next session handshake, failing on a reported loss or after 5 s.
async fn ready(worker: &mut Worker, step: &str) {
    let next = async {
        loop {
            match receive_event(worker).await {
                Payload::Profile { .. } => break,
                Payload::Lost => panic!("the session was reported lost"),
                _ => {}
            }
        }
    };
    tokio::time::timeout(Duration::from_secs(5), next)
        .await
        .unwrap_or_else(|_| panic!("no {step} handshake within 5 s"));
}
