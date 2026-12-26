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
    a.cancel(invite.uid).await.unwrap();
    assert_eq!(stage(&mut rx, Stage::Cancelled).await.done, 8192);
    let mut byte = [0u8; 1];
    let closed = timeout(Duration::from_secs(2), stream.read(&mut byte))
        .await
        .unwrap();
    assert!(!matches!(closed, Ok(1)));
    a.stop().await.unwrap();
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
