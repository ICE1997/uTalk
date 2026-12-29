use std::{fs, net::Ipv4Addr, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream, UdpSocket},
    sync::mpsc::{self, UnboundedReceiver},
    time::timeout,
};
use utalk_core::{Config, Event, Handle, Peer, Stage, Transfer, start_with_files};
use utalk_protocol::{Body, Codec, IpMsg};

type Events = UnboundedReceiver<Event>;
async fn launch(cfg: Config) -> (Handle, Events) {
    let (tx, rx) = mpsc::unbounded_channel();
    let h = start_with_files(cfg, move |e| {
        let _ = tx.send(e);
    })
    .await
    .unwrap();
    (h, rx)
}
async fn event(rx: &mut Events) -> Event {
    timeout(Duration::from_secs(5), rx.recv())
        .await
        .unwrap()
        .unwrap()
}
async fn peer(rx: &mut Events) -> Peer {
    let first = event(rx).await;
    let Event::Online { peer } = first else {
        panic!("{first:?}")
    };
    peer
}
async fn stage(rx: &mut Events, stage: Stage) -> Transfer {
    loop {
        if let Event::Transfer { item } = event(rx).await {
            if item.stage == stage {
                return item;
            }
            assert_eq!(item.stage, Stage::Transferring, "{item:?}");
        }
    }
}
async fn pair() -> (Handle, Events, Handle, Events, Peer) {
    let (b, mut rb) = launch(Config::local("B".into())).await;
    let mut cfg = Config::local("A".into());
    cfg.targets.push(b.addr());
    let (a, mut ra) = launch(cfg).await;
    a.discover().await.unwrap();
    let p = peer(&mut ra).await;
    peer(&mut rb).await;
    (a, ra, b, rb, p)
}
#[tokio::test]
async fn confirm_before_download_no_clobber_and_exact_content() {
    let (a, mut ra, b, mut rb, p) = pair().await;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("截图.png");
    let data: Vec<u8> = (0..1_357_899).map(|i| i as u8).collect();
    fs::write(&path, &data).unwrap();
    a.offer(p.addr, p.user, p.host, path.clone(), true)
        .await
        .unwrap();
    let tx = stage(&mut ra, Stage::Waiting).await;
    let rx = stage(&mut rb, Stage::Waiting).await;
    assert!(rx.file.image && !rx.outgoing && tx.outgoing && rx.path.is_none());
    assert_eq!(rx.file.name, "截图.png");
    assert_ne!(tx.uid, rx.uid);
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    b.accept(rx.uid.clone(), dir.path().into()).await.unwrap();
    assert!(b.accept(rx.uid, dir.path().into()).await.is_err());
    let received = stage(&mut rb, Stage::Completed).await;
    assert_eq!(received.done, data.len() as u64);
    assert_eq!(received.path.unwrap(), dir.path().join("截图 (1).png"));
    assert_eq!(fs::read(dir.path().join("截图 (1).png")).unwrap(), data);
    assert_eq!(fs::read(path).unwrap(), data);
    assert_eq!(stage(&mut ra, Stage::Completed).await.done, received.done);
    a.stop().await.unwrap();
    b.stop().await.unwrap();
}

/// A pasted picture from uTalk or IPMsg arrives as a clipboard image offer.
/// It is received unasked within the size limit, as 内网通 images are.
#[tokio::test]
async fn clipboard_images_are_received_unasked_within_the_limit() {
    let (a, mut ra, b, mut rb, p) = pair().await;
    let src = tempfile::tempdir().unwrap();
    let inbox = tempfile::tempdir().unwrap();
    let path = src.path().join("图片-1.png");
    let data: Vec<u8> = (0..6006).map(|i| i as u8).collect();
    fs::write(&path, &data).unwrap();
    let text = src.path().join("说明.txt");
    fs::write(&text, b"x").unwrap();

    a.offer(p.addr, p.user.clone(), p.host.clone(), path.clone(), true)
        .await
        .unwrap();
    let rx = stage(&mut rb, Stage::Waiting).await;
    assert!(rx.file.image);
    let dir = inbox.path().to_owned();
    // Too large for the limit, or limited to one 内网通 device: left waiting.
    assert!(
        b.receive_image(rx.uid.clone(), None, dir.clone(), 6005)
            .await
            .is_err()
    );
    assert!(
        b.receive_image(rx.uid.clone(), Some("b".repeat(32)), dir.clone(), 1 << 20)
            .await
            .is_err()
    );
    b.receive_image(rx.uid.clone(), None, dir.clone(), 1 << 20)
        .await
        .unwrap();
    let done = stage(&mut rb, Stage::Completed).await;
    assert_eq!(fs::read(done.path.unwrap()).unwrap(), data);
    stage(&mut ra, Stage::Waiting).await;
    stage(&mut ra, Stage::Completed).await;

    // A file that is not a picture is never received unasked.
    a.offer(p.addr, p.user, p.host, text, false).await.unwrap();
    let rx = stage(&mut rb, Stage::Waiting).await;
    assert!(b.receive_image(rx.uid, None, dir, 1 << 20).await.is_err());
    a.stop().await.unwrap();
    b.stop().await.unwrap();
}

#[tokio::test]
async fn reject_clears_offer_and_disconnect_invalidates_pending() {
    let (a, mut ra, b, mut rb, p) = pair().await;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("note.txt");
    fs::write(&path, "test").unwrap();
    assert!(
        a.offer(
            p.addr,
            "unknown".into(),
            p.host.clone(),
            path.clone(),
            false
        )
        .await
        .is_err()
    );
    for reject in [true, false] {
        a.offer(p.addr, p.user.clone(), p.host.clone(), path.clone(), false)
            .await
            .unwrap();
        let tx = stage(&mut ra, Stage::Waiting).await;
        let rx = stage(&mut rb, Stage::Waiting).await;
        if reject {
            b.cancel(rx.uid).await.unwrap();
            stage(&mut rb, Stage::Rejected).await;
            assert_eq!(stage(&mut ra, Stage::Rejected).await.uid, tx.uid);
            assert!(a.cancel(tx.uid).await.is_err());
        } else {
            a.stop().await.unwrap();
            stage(&mut ra, Stage::Cancelled).await;
            stage(&mut rb, Stage::Cancelled).await;
        }
    }
    b.stop().await.unwrap();
}

#[tokio::test]
async fn only_matching_request_can_read_selected_bytes_once() {
    let (a, mut ra, _b, mut rb, p) = pair().await;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("note.txt");
    fs::write(&path, b"abcdef").unwrap();
    a.offer(p.addr, p.user.clone(), p.host.clone(), path, false)
        .await
        .unwrap();
    let t = stage(&mut rb, Stage::Waiting).await;
    stage(&mut ra, Stage::Waiting).await;
    for (user, id, offset, expected) in [
        ("x", t.file.id, 0, ""),
        (&*p.user, t.file.id + 1, 0, ""),
        (&*p.user, t.file.id, 7, ""),
        (&*p.user, t.file.id, 2, "cdef"),
    ] {
        let mut stream = TcpStream::connect(a.addr()).await.unwrap();
        let req = format!(
            "1@shiyeline:3:{user}:{}:96:{:x}:{id:x}:{offset:x}:\0",
            p.host, t.packet
        );
        stream.write_all(&req.as_bytes()[..10]).await.unwrap();
        stream.write_all(&req.as_bytes()[10..]).await.unwrap();
        let mut out = String::new();
        timeout(Duration::from_secs(3), stream.read_to_string(&mut out))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(out, expected);
    }
    stage(&mut ra, Stage::Completed).await;
    a.stop().await.unwrap();
}

#[tokio::test]
async fn legacy_short_stream_does_not_publish_or_leave_partial_file() {
    let (a, mut ra) = launch(Config::local("A".into())).await;
    let (listener, sock) = loop {
        let tcp = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        if let Ok(udp) = UdpSocket::bind(tcp.local_addr().unwrap()).await {
            break (tcp, udp);
        }
    };
    sock.send_to(
        b"1@shiyeline:99:u:h:2097440:\0\x31\x37:x:ff:0:1:\x07\0",
        a.addr(),
    )
    .await
    .unwrap();
    peer(&mut ra).await;
    let rx = stage(&mut ra, Stage::Waiting).await;
    let dir = tempfile::tempdir().unwrap();
    a.accept(rx.uid, dir.path().into()).await.unwrap();
    let (mut stream, _) = timeout(Duration::from_secs(3), listener.accept())
        .await
        .unwrap()
        .unwrap();
    let mut buf = vec![];
    while buf.last() != Some(&0) {
        buf.push(stream.read_u8().await.unwrap());
    }
    assert_eq!(
        IpMsg::new("a", "b").unwrap().decode(&buf).unwrap().body,
        Body::GetFile {
            packet: 99,
            file: 17,
            offset: 0
        }
    );
    stream.write_all(b"short").await.unwrap();
    stream.shutdown().await.unwrap();
    stage(&mut ra, Stage::Failed).await;
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
    a.stop().await.unwrap();
}

#[tokio::test]
async fn shiyeline_getfile_waits_for_data_without_nul_or_half_close() {
    let (a, mut ra, _b, mut rb, p) = pair().await;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("中文 测试.txt");
    fs::write(&path, b"hello").unwrap();
    a.offer(p.addr, p.user.clone(), p.host.clone(), path, false)
        .await
        .unwrap();
    let t = stage(&mut rb, Stage::Waiting).await;
    stage(&mut ra, Stage::Waiting).await;
    let mut stream = TcpStream::connect(a.addr()).await.unwrap();
    let req = format!(
        "1@shiyeline:6:{}:{}:96:{:x}:{:x}:",
        p.user, p.host, t.packet, t.file.id
    );
    stream.write_all(req.as_bytes()).await.unwrap();
    let mut out = Vec::new();
    assert!(
        timeout(Duration::from_millis(60), stream.read_to_end(&mut out))
            .await
            .is_err()
    );
    assert!(out.is_empty());
    stream.write_all(b"0:").await.unwrap();
    timeout(Duration::from_secs(2), stream.read_to_end(&mut out))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(out, b"hello");
    stage(&mut ra, Stage::Completed).await;
    a.stop().await.unwrap();
}

#[tokio::test]
async fn shiyeline_file_offer_zero_id_and_padded_size() {
    let (a, mut rx) = launch(Config::local("QA".into())).await;
    let sock = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let offer =
        b"1@shiyeline:77:u:h:2097440:\0\x30:\xd6\xd0\xce\xc4 test.txt:000001036:1bc:1:\x07\0";
    for _ in 0..2 {
        sock.send_to(offer, a.addr()).await.unwrap();
        let mut buf = [0; 256];
        let n = timeout(Duration::from_secs(2), sock.recv(&mut buf))
            .await
            .unwrap()
            .unwrap();
        assert!(buf[..n].ends_with(b":33:77\0"));
    }
    peer(&mut rx).await;
    let t = stage(&mut rx, Stage::Waiting).await;
    assert_eq!(t.file.name, "中文 test.txt");
    assert_eq!((t.file.id, t.file.size), (0, 4150));
    a.cancel(t.uid).await.unwrap();
    stage(&mut rx, Stage::Rejected).await;
    let mut buf = [0; 256];
    let n = timeout(Duration::from_secs(2), sock.recv(&mut buf))
        .await
        .unwrap()
        .unwrap();
    assert!(buf[..n].ends_with(b":230:4d\0\x30\0"));
    a.stop().await.unwrap()
}

#[tokio::test]
async fn nwt_rejection_checks_peer_packet_and_file_before_closing() {
    let (a, mut rx) = launch(Config::local("QA".into())).await;
    let sock = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    sock.send_to(b"1@shiyeline:88:u:h:3:tester\0G\0", a.addr())
        .await
        .unwrap();
    let p = peer(&mut rx).await;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("note.txt");
    fs::write(&path, b"abc").unwrap();
    a.offer(p.addr, p.user, p.host, path, false).await.unwrap();
    let offer = stage(&mut rx, Stage::Waiting).await;
    let (packet, file) = (offer.packet, offer.file.id);
    let reject = |u: &str, p: u64, f: u32| format!("1:77:{u}:h:230:{p:x}\0{f:x}\0");
    for wrong in [
        reject("other", packet, file),
        reject("u", packet + 1, file),
        reject("u", packet, file + 1),
        format!("1@shiyeline:77:u:h:230:{packet}{file}:\0"),
    ] {
        sock.send_to(wrong.as_bytes(), a.addr()).await.unwrap();
    }
    assert!(timeout(Duration::from_millis(80), rx.recv()).await.is_err());
    sock.send_to(reject("u", packet, file).as_bytes(), a.addr())
        .await
        .unwrap();
    assert_eq!(stage(&mut rx, Stage::Rejected).await.uid, offer.uid);
    a.stop().await.unwrap();
}

#[tokio::test]
async fn udp_exit_does_not_truncate_the_last_bytes_of_a_tcp_download() {
    let (a, mut rx) = launch(Config::local("recv".into())).await;
    let (listener, sock) = loop {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        if let Ok(sock) = UdpSocket::bind(listener.local_addr().unwrap()).await {
            break (listener, sock);
        }
    };
    sock.send_to(b"1:44:u:h:2097440:\0\x31:note.bin:5:0:1:\x07\0", a.addr())
        .await
        .unwrap();
    peer(&mut rx).await;
    let invite = stage(&mut rx, Stage::Waiting).await;
    let dir = tempfile::tempdir().unwrap();
    a.accept(invite.uid, dir.path().into()).await.unwrap();
    let (mut tcp, _) = timeout(Duration::from_secs(2), listener.accept())
        .await
        .unwrap()
        .unwrap();
    while tcp.read_u8().await.unwrap() != 0 {}
    tcp.write_all(b"he").await.unwrap();
    sock.send_to(b"1:45:u:h:2:\0", a.addr()).await.unwrap();
    loop {
        match event(&mut rx).await {
            Event::Offline { .. } => break,
            Event::Transfer { item } => assert_eq!(item.stage, Stage::Transferring),
            _ => {}
        }
    }
    tcp.write_all(b"llo").await.unwrap();
    tcp.shutdown().await.unwrap();
    let item = stage(&mut rx, Stage::Completed).await;
    assert_eq!(fs::read(item.path.unwrap()).unwrap(), b"hello");
    a.stop().await.unwrap();
}

#[tokio::test]
async fn cancel_in_flight_removes_partial_download_and_keeps_existing_file() {
    end_active_download(false).await;
}

#[tokio::test]
async fn stopping_session_interrupts_stalled_download_without_publishing() {
    end_active_download(true).await;
}

async fn end_active_download(stopping: bool) {
    let (a, mut rx) = launch(Config::local("QA".into())).await;
    let (listener, sock) = loop {
        let tcp = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        if let Ok(udp) = UdpSocket::bind(tcp.local_addr().unwrap()).await {
            break (tcp, udp);
        }
    };
    let dir = tempfile::tempdir().unwrap();
    let old = dir.path().join("note.bin");
    fs::write(&old, b"original").unwrap();
    sock.send_to(
        b"1:44:u:h:2097440:\0\x31:note.bin:100000:0:1:\x07\0",
        a.addr(),
    )
    .await
    .unwrap();
    peer(&mut rx).await;
    let invite = stage(&mut rx, Stage::Waiting).await;
    a.accept(invite.uid.clone(), dir.path().into())
        .await
        .unwrap();
    let (mut stream, _) = timeout(Duration::from_secs(2), listener.accept())
        .await
        .unwrap()
        .unwrap();
    while stream.read_u8().await.unwrap() != 0 {}
    stream.write_all(&[7u8; 8192]).await.unwrap();
    loop {
        let t = stage(&mut rx, Stage::Transferring).await;
        if t.done == 8192 {
            break;
        }
    }
    if stopping {
        timeout(Duration::from_secs(2), a.stop())
            .await
            .unwrap()
            .unwrap();
    } else {
        a.cancel(invite.uid).await.unwrap();
    }
    let event = stage(&mut rx, Stage::Cancelled).await;
    assert_eq!(event.done, 8192);
    assert_eq!(event.interrupted, stopping);
    assert_eq!(event.retained, 0); // legacy IPMsg has no authenticated resume source
    let mut byte = [0u8; 1];
    let closed = timeout(Duration::from_secs(2), stream.read(&mut byte))
        .await
        .unwrap();
    assert!(!matches!(closed, Ok(1)));
    if !stopping {
        a.stop().await.unwrap();
    }
    assert_eq!(fs::read(old).unwrap(), b"original");
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
}

#[tokio::test]
async fn clipboard_to_nwt_uses_regular_png_until_capability_is_advertised() {
    let (a, mut rx) = launch(Config::local("QA".into())).await;
    let sock = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("测试.png");
    fs::write(&path, b"png fixture").unwrap();
    for (cmd, enabled) in [(3u32, false), (3 | 0x08000000, true)] {
        let entry = format!("1@shiyeline:77:u:h:{cmd}:peer\0group\0");
        sock.send_to(entry.as_bytes(), a.addr()).await.unwrap();
        let p = peer(&mut rx).await;
        assert_eq!(p.clipboard, enabled);
        a.offer(p.addr, p.user, p.host, path.clone(), true)
            .await
            .unwrap();
        let mut data = [0u8; 512];
        let n = timeout(Duration::from_secs(2), sock.recv(&mut data))
            .await
            .unwrap()
            .unwrap();
        let decoded = IpMsg::new("u", "h").unwrap().decode(&data[..n]).unwrap();
        let Body::Files { files, .. } = decoded.body else {
            panic!()
        };
        assert_eq!(files[0].name, "测试.png");
        assert_eq!(files[0].image, enabled);
        let local = stage(&mut rx, Stage::Waiting).await;
        assert!(local.file.image);
        a.cancel(local.uid).await.unwrap();
        stage(&mut rx, Stage::Cancelled).await;
    }
    a.stop().await.unwrap()
}

#[tokio::test]
async fn batch_promotes_in_order_and_cancels_without_advertising() {
    let (a, mut ra, b, mut rb, peer) = pair().await;
    let dir = tempfile::tempdir().unwrap();
    let mut waiting = vec![];
    let mut queued = vec![];
    for i in 0..6 {
        let name = format!("样本 {i}.txt");
        let path = dir.path().join(&name);
        fs::write(&path, name.as_bytes()).unwrap();
        a.offer(peer.addr, peer.user.clone(), peer.host.clone(), path, false)
            .await
            .unwrap();
        if i < 3 {
            stage(&mut ra, Stage::Waiting).await;
            waiting.push(stage(&mut rb, Stage::Waiting).await);
        } else {
            queued.push(stage(&mut ra, Stage::Queued).await);
        }
    }
    a.cancel(queued[1].uid.clone()).await.unwrap();
    assert_eq!(stage(&mut ra, Stage::Cancelled).await.uid, queued[1].uid);
    assert!(
        timeout(Duration::from_millis(220), rb.recv())
            .await
            .is_err()
    );
    b.cancel(waiting[0].uid.clone()).await.unwrap();
    stage(&mut rb, Stage::Rejected).await;
    stage(&mut ra, Stage::Rejected).await;
    assert_eq!(stage(&mut ra, Stage::Waiting).await.uid, queued[0].uid);
    assert_eq!(stage(&mut rb, Stage::Waiting).await.file.name, "样本 3.txt");
    let destination = dir.path().join("改名.txt");
    fs::write(&destination, "原件").unwrap();
    b.accept_as(waiting[1].uid.clone(), destination.clone())
        .await
        .unwrap();
    // The sender can free a slot and send the next UDP invitation while the
    // receiver still finalizes the previous TCP download. Check both events
    // exactly once, keeping the ordering assertions on the sender below.
    let mut saved = None;
    let mut offered = false;
    while saved.is_none() || !offered {
        let Event::Transfer { item } = event(&mut rb).await else {
            continue;
        };
        match item.stage {
            Stage::Transferring => assert_eq!(item.uid, waiting[1].uid),
            Stage::Completed if saved.is_none() => {
                assert_eq!(item.uid, waiting[1].uid);
                saved = Some(item.path.unwrap());
            }
            Stage::Waiting if !offered => {
                assert_eq!(item.file.name, "样本 5.txt");
                offered = true;
            }
            _ => panic!("unexpected transfer event {item:?}"),
        }
    }
    let saved = saved.unwrap();
    assert_eq!(fs::read_to_string(destination).unwrap(), "原件");
    assert_eq!(saved, dir.path().join("改名 (1).txt"));
    assert_eq!(fs::read_to_string(saved).unwrap(), "样本 1.txt");
    stage(&mut ra, Stage::Completed).await;
    assert_eq!(stage(&mut ra, Stage::Waiting).await.uid, queued[2].uid);
    b.accept_unless_exists(waiting[2].uid.clone(), dir.path().to_path_buf())
        .await
        .unwrap();
    assert_eq!(
        stage(&mut rb, Stage::Rejected).await.detail.as_deref(),
        Some("已跳过同名项目")
    );
    assert_eq!(
        fs::read_to_string(dir.path().join("样本 2.txt")).unwrap(),
        "样本 2.txt"
    );
    a.stop().await.unwrap();
    b.stop().await.unwrap();
}

#[tokio::test]
async fn live_limit_change_promotes_queued_downloads_and_reports_elapsed_time() {
    let (a, mut ra, b, mut rb, p) = pair().await;
    let dir = tempfile::tempdir().unwrap();
    let data = vec![0x37u8; 128 * 1024];
    let limits = utalk_core::TransferLimits {
        parallel: 2,
        download_kib: 128,
        upload_kib: 0,
        active_send: false,
    };
    b.set_transfer_limits(limits).await.unwrap();
    let mut ids = vec![];
    for i in 0..3 {
        let path = dir.path().join(format!("case-{i}"));
        fs::write(&path, &data).unwrap();
        a.offer(p.addr, p.user.clone(), p.host.clone(), path, false)
            .await
            .unwrap();
        stage(&mut ra, Stage::Waiting).await;
        ids.push(stage(&mut rb, Stage::Waiting).await.uid);
    }
    for (i, uid) in ids.iter().enumerate() {
        b.accept(uid.clone(), dir.path().into()).await.unwrap();
        let want = if i == 2 {
            Stage::Queued
        } else {
            Stage::Transferring
        };
        assert_eq!(&stage(&mut rb, want).await.uid, uid);
    }
    b.set_transfer_limits(utalk_core::TransferLimits {
        parallel: 3,
        ..limits
    })
    .await
    .unwrap();
    assert_eq!(stage(&mut rb, Stage::Transferring).await.uid, ids[2]);
    tokio::time::sleep(Duration::from_millis(160)).await;
    b.set_transfer_limits(utalk_core::TransferLimits::default())
        .await
        .unwrap();
    for _ in 0..3 {
        let t = stage(&mut rb, Stage::Completed).await;
        assert!(t.elapsed_ms >= 140);
        assert_eq!(fs::read(t.path.unwrap()).unwrap(), data);
    }
    a.stop().await.unwrap();
    b.stop().await.unwrap();
}

#[tokio::test]
async fn only_three_downloads_start_until_a_worker_is_free() {
    let (a, mut events) = launch(Config::local("QA".into())).await;
    let (tcp, udp) = loop {
        let tcp = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        if let Ok(udp) = UdpSocket::bind(tcp.local_addr().unwrap()).await {
            break (tcp, udp);
        }
    };
    let dir = tempfile::tempdir().unwrap();
    let mut ids = vec![];
    let mut streams = vec![];
    for i in 1..=5 {
        let bytes = format!("1:{i}:u:h:2097440:\0{i}:file{i}.bin:10:0:1:\x07\0");
        udp.send_to(bytes.as_bytes(), a.addr()).await.unwrap();
        let offer = stage(&mut events, Stage::Waiting).await;
        a.accept(offer.uid.clone(), dir.path().into())
            .await
            .unwrap();
        if i <= 3 {
            stage(&mut events, Stage::Transferring).await;
            streams.push(
                timeout(Duration::from_secs(2), tcp.accept())
                    .await
                    .unwrap()
                    .unwrap()
                    .0,
            );
        } else {
            stage(&mut events, Stage::Queued).await;
            assert!(
                a.accept(offer.uid.clone(), dir.path().into())
                    .await
                    .is_err()
            );
        }
        ids.push(offer.uid);
    }
    assert!(
        timeout(Duration::from_millis(200), tcp.accept())
            .await
            .is_err()
    );
    a.cancel(ids[4].clone()).await.unwrap();
    assert_eq!(stage(&mut events, Stage::Cancelled).await.uid, ids[4]);
    a.cancel(ids[0].clone()).await.unwrap();
    stage(&mut events, Stage::Cancelled).await;
    assert_eq!(stage(&mut events, Stage::Transferring).await.uid, ids[3]);
    let (mut last, _) = timeout(Duration::from_secs(2), tcp.accept())
        .await
        .unwrap()
        .unwrap();
    while last.read_u8().await.unwrap() != 0 {}
    last.write_all(&[7; 8]).await.unwrap();
    loop {
        let item = stage(&mut events, Stage::Transferring).await;
        if item.bps > 0 {
            assert_eq!(item.done, 8);
            break;
        }
    }
    last.write_all(&[9; 8]).await.unwrap();
    let done = stage(&mut events, Stage::Completed).await;
    assert_eq!(done.uid, ids[3]);
    a.stop().await.unwrap();
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
}

#[tokio::test]
async fn a_slow_recipient_does_not_block_another_contact() {
    let (sender, mut events, b, mut rb, first) = pair().await;
    let mut cfg = Config::local("C".into());
    cfg.targets.push(sender.addr());
    let (c, mut rc) = launch(cfg).await;
    c.discover().await.unwrap();
    let other = peer(&mut events).await;
    peer(&mut rc).await;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("batch.txt");
    fs::write(&path, b"test").unwrap();
    for _ in 0..4 {
        sender
            .offer(
                first.addr,
                first.user.clone(),
                first.host.clone(),
                path.clone(),
                false,
            )
            .await
            .unwrap();
    }
    for _ in 0..3 {
        stage(&mut rb, Stage::Waiting).await;
    }
    sender
        .offer(other.addr, other.user, other.host, path, false)
        .await
        .unwrap();
    let t = stage(&mut rc, Stage::Waiting).await;
    c.accept(t.uid, dir.path().into()).await.unwrap();
    assert_eq!(stage(&mut rc, Stage::Completed).await.done, 4);
    assert!(
        timeout(Duration::from_millis(200), rb.recv())
            .await
            .is_err()
    );
    sender.stop().await.unwrap();
    b.stop().await.unwrap();
    c.stop().await.unwrap();
}

/// Exercise real loopback UDP/TCP sockets across repeated session lifetimes.
/// scripts/test-stability.ps1 extends this test and samples the test process.
#[tokio::test]
async fn reconnect_and_verify_loopback_files() {
    let seconds = std::env::var("UTALK_STRESS_SECONDS")
        .map(|v| v.parse::<u64>().expect("invalid UTALK_STRESS_SECONDS"))
        .unwrap_or(0);
    assert!(seconds <= 8 * 3600);
    let start = std::time::Instant::now();
    let mut rounds = 0u64;
    let mut total = 0u64;
    loop {
        let (a, mut ra, b, mut rb, p) = pair().await;
        let content = format!("往返确认 {rounds}");
        b.send(a.addr(), content.clone()).await.unwrap();
        let Event::Outgoing { id, .. } = event(&mut rb).await else {
            panic!("missing send")
        };
        assert!(
            matches!(event(&mut ra).await,Event::Incoming{id:i,text,..} if text==content && i==id)
        );
        assert!(matches!(event(&mut rb).await,Event::Delivered{id:i,..} if i==id));

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("回环.bin");
        let size = if rounds == 0 {
            8 * 1024 * 1024 + 17
        } else {
            256 * 1024 + 1
        };
        let mut data = vec![rounds as u8; size];
        data[..8].copy_from_slice(&rounds.to_le_bytes());
        fs::write(&path, &data).unwrap();
        a.offer(p.addr, p.user, p.host, path, false).await.unwrap();
        let sent = stage(&mut ra, Stage::Waiting).await;
        let recv = stage(&mut rb, Stage::Waiting).await;
        b.accept(recv.uid.clone(), dir.path().into()).await.unwrap();
        let received = stage(&mut rb, Stage::Completed).await;
        let uploaded = stage(&mut ra, Stage::Completed).await;
        assert_eq!(received.uid, recv.uid);
        assert_eq!(uploaded.uid, sent.uid);
        assert_eq!(received.done, size as u64);
        assert_eq!(uploaded.done, received.done);
        assert!(fs::read(received.path.unwrap()).unwrap() == data);
        a.stop().await.unwrap();
        b.stop().await.unwrap();
        drop(dir);
        total += size as u64;
        rounds += 1;
        if start.elapsed().as_secs() >= seconds {
            break;
        }
        tokio::time::sleep(Duration::from_millis(950)).await;
    }
    println!(
        "rounds={rounds} verified_bytes={total} elapsed={:?}",
        start.elapsed()
    );
}
