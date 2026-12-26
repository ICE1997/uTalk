use std::{
    net::{Ipv4Addr, SocketAddr, SocketAddrV4},
    time::Duration,
};
use tokio::{
    net::UdpSocket,
    sync::mpsc::{self, UnboundedReceiver},
    time::timeout,
};
use utalk_core::{Charset, Client, Config, Error, Event, Handle, start};
use utalk_protocol::{Body, Codec, IpMsg};

#[tokio::test]
async fn live_targets_change_without_rebinding_or_leaking_from_loopback() {
    let sock = raw().await;
    let (node, mut events) = session(Config::local("local".into())).await;
    let original = node.addr();
    assert!(matches!(
        node.set_targets(vec!["192.0.2.5:2425".parse().unwrap()])
            .await,
        Err(Error::Address)
    ));
    node.set_targets(vec![addr(&sock)]).await.unwrap();
    let (_, from) = receive(&sock).await;
    assert_eq!(from, original);
    sock.send_to(b"1:1:user:pc:3:nick", from).await.unwrap();
    assert!(matches!(event(&mut events).await, Event::Online { .. }));
    sock.send_to(b"1:2:old:pc:2:", from).await.unwrap();
    sock.send_to(b"1:3:user:pc:32:ok", from).await.unwrap();
    assert!(matches!(event(&mut events).await, Event::Incoming { .. }));
    node.set_targets(vec![]).await.unwrap();
    node.stop().await.unwrap();
    assert!(matches!(event(&mut events).await, Event::Offline { .. }));
    assert!(
        timeout(Duration::from_millis(100), sock.recv_from(&mut [0; 512]))
            .await
            .is_err()
    );
}

#[tokio::test]
async fn periodic_discovery_and_silent_peer_expiry() {
    let sock = raw().await;
    let (node, mut events) = session(Config::local("local".into())).await;
    node.set_targets(vec![addr(&sock)]).await.unwrap();
    receive(&sock).await;
    sock.send_to(b"1:1:u:h:3:nick", node.addr()).await.unwrap();
    assert!(matches!(event(&mut events).await, Event::Online { .. }));
    tokio::time::pause();
    for _ in 0..3 {
        tokio::time::advance(Duration::from_secs(91)).await;
        tokio::task::yield_now().await;
        assert!(events.try_recv().is_err());
    }
    tokio::time::advance(Duration::from_secs(10)).await;
    let Event::Offline { last_seen, .. } = event(&mut events).await else {
        panic!()
    };
    let wall = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64;
    // Tokio's clock jumped while the wall clock stood still.
    assert!((wall - last_seen) >= 283_000);
    tokio::time::resume();
    for _ in 0..3 {
        assert_eq!(receive(&sock).await.1, node.addr());
    }
    node.stop().await.unwrap();
}

async fn session(cfg: Config) -> (Handle, UnboundedReceiver<Event>) {
    let (tx, rx) = mpsc::unbounded_channel();
    let node = start(cfg, move |e| {
        let _ = tx.send(e);
    })
    .await
    .unwrap();
    (node, rx)
}
async fn event(rx: &mut UnboundedReceiver<Event>) -> Event {
    timeout(Duration::from_secs(5), rx.recv())
        .await
        .unwrap()
        .unwrap()
}
async fn raw() -> UdpSocket {
    UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap()
}
fn addr(s: &UdpSocket) -> SocketAddrV4 {
    let SocketAddr::V4(a) = s.local_addr().unwrap() else {
        unreachable!()
    };
    a
}
async fn receive(sock: &UdpSocket) -> (Vec<u8>, SocketAddrV4) {
    let mut buf = [0; 8192];
    let (n, SocketAddr::V4(source)) = timeout(Duration::from_secs(3), sock.recv_from(&mut buf))
        .await
        .unwrap()
        .unwrap()
    else {
        unreachable!()
    };
    (buf[..n].to_vec(), source)
}

#[tokio::test]
async fn discovery_both_directions_ack_and_shutdown() {
    let (b, mut rb) = session(Config::local("乙".into())).await;
    let mut cfg = Config::local("甲".into());
    cfg.targets.push(b.addr());
    let (a, mut ra) = session(cfg).await;
    a.discover().await.unwrap();
    assert!(matches!(event(&mut rb).await,Event::Online{peer} if peer.nick=="甲"));
    assert!(
        matches!(event(&mut ra).await,Event::Online{peer} if peer.nick=="乙" && peer.charset==Charset::Utf8)
    );
    for reverse in [false, true] {
        let (from, to, tx, rx) = if reverse {
            (&b, &a, &mut rb, &mut ra)
        } else {
            (&a, &b, &mut ra, &mut rb)
        };
        let message = "你好: 中文和表情 😀\n第二行";
        from.send(to.addr(), message.into()).await.unwrap();
        let Event::Outgoing { id, .. } = event(tx).await else {
            panic!()
        };
        assert!(matches!(event(rx).await,Event::Incoming{id:i,text,..} if text==message && i==id));
        assert!(matches!(event(tx).await,Event::Delivered{id:i,..} if i==id));
    }
    a.stop().await.unwrap();
    assert!(matches!(event(&mut rb).await,Event::Offline{addr, ..} if addr==a.addr()));
    assert!(matches!(
        b.send(a.addr(), "下线".into()).await,
        Err(Error::Offline)
    ));
    b.stop().await.unwrap();
}

// Exercise many discovery periods without claiming a real two-device soak.
// Only the clock jumps. Both endpoints, packets, receipts and sockets are real.
#[tokio::test]
async fn accelerated_liveness_across_320_discovery_intervals() {
    let (b, mut rb) = session(Config::local("乙".into())).await;
    let mut cfg = Config::local("甲".into());
    cfg.targets.push(b.addr());
    let (a, mut ra) = session(cfg).await;
    a.discover().await.unwrap();
    assert!(matches!(event(&mut rb).await, Event::Online { .. }));
    assert!(matches!(event(&mut ra).await, Event::Online { .. }));
    for step in 0..320 {
        tokio::time::pause();
        tokio::time::advance(Duration::from_secs(90)).await;
        tokio::time::resume();
        let (from, to, tx, rx) = if step % 2 == 0 {
            (&a, &b, &mut ra, &mut rb)
        } else {
            (&b, &a, &mut rb, &mut ra)
        };
        let message = format!("本机测试 {step}");
        from.send(to.addr(), message.clone()).await.unwrap();
        let Event::Outgoing { id, .. } = event(tx).await else {
            panic!("unexpected presence change")
        };
        assert!(matches!(event(rx).await,Event::Incoming{id:i,text,..} if i==id && text==message));
        assert!(matches!(event(tx).await,Event::Delivered{id:i,..} if i==id));
    }
    a.stop().await.unwrap();
    b.stop().await.unwrap();
}

#[tokio::test]
async fn nwt_legacy_peer_and_duplicate_delivery() {
    let sock = raw().await;
    let (a, mut events) = session(Config::local("小明".into())).await;
    sock.send_to(b"1@shiyeline:9:u:h:3:guest\0group\0opaque\0", a.addr())
        .await
        .unwrap();
    assert!(
        matches!(event(&mut events).await,Event::Online{peer} if peer.client==Client::Nwt && peer.charset==Charset::Gbk)
    );
    for _ in 0..2 {
        sock.send_to(b"1@shiyeline:10:u:h:288:\xc4\xe3\xba\xc3:OK\0", a.addr())
            .await
            .unwrap();
        let (data, src) = receive(&sock).await;
        assert_eq!(src, a.addr());
        assert!(data.ends_with(b":33:10\0"));
    }
    assert!(matches!(event(&mut events).await,Event::Incoming{id:10,text,..} if text=="你好:OK"));
    assert!(events.try_recv().is_err());
    a.send(addr(&sock), "你好".into()).await.unwrap();
    assert!(receive(&sock).await.0.ends_with(b":288:\xc4\xe3\xba\xc3\0"));
    assert!(matches!(
        a.send(addr(&sock), "😀".into()).await,
        Err(Error::Wire(_))
    ));
    a.stop().await.unwrap();
}

#[tokio::test]
async fn lost_ack_retry_and_wrong_sender_cannot_confirm() {
    let sock = raw().await;
    let other = raw().await;
    let (a, mut events) = session(Config::local("sender".into())).await;
    sock.send_to(b"1:1:u:h:3:nick", a.addr()).await.unwrap();
    assert!(matches!(event(&mut events).await, Event::Online { .. }));
    a.send(addr(&sock), "消息".into()).await.unwrap();
    let Event::Outgoing { id, .. } = event(&mut events).await else {
        panic!()
    };
    let first = receive(&sock).await.0;
    let ack = IpMsg::new("u", "h")
        .unwrap()
        .encode(5, &Body::Ack(id), Charset::Gbk)
        .unwrap();
    other.send_to(&ack, a.addr()).await.unwrap();
    sock.send_to(b"1:19:u:h:33:9999999999\0", a.addr())
        .await
        .unwrap();
    for _ in 0..2 {
        assert_eq!(receive(&sock).await.0, first)
    }
    assert!(matches!(event(&mut events).await,Event::Timeout{id:i,..} if i==id));
    a.send_checked(addr(&sock), "u".into(), "h".into(), "消息".into())
        .await
        .unwrap();
    let Event::Outgoing { id: new_id, .. } = event(&mut events).await else {
        panic!()
    };
    assert_ne!(new_id, id);
    assert_ne!(receive(&sock).await.0, first);
    // A late ACK of the old packet must not confirm the new one.
    sock.send_to(&ack, a.addr()).await.unwrap();
    let new_ack = IpMsg::new("u", "h")
        .unwrap()
        .encode(6, &Body::Ack(new_id), Charset::Gbk)
        .unwrap();
    sock.send_to(&new_ack, a.addr()).await.unwrap();
    assert!(matches!(event(&mut events).await,Event::Delivered{id:i,..} if i==new_id));
    a.stop().await.unwrap();
}

#[tokio::test]
async fn malformed_unsupported_and_unrequested_ack() {
    let sock = raw().await;
    let (a, mut events) = session(Config::local("test".into())).await;
    for packet in [
        b"broken".as_slice(),
        b"1:3:u:h:4194336:encrypted",
        b"1:2:u:h:32:one",
    ] {
        sock.send_to(packet, a.addr()).await.unwrap();
    }
    assert!(matches!(event(&mut events).await, Event::Online { .. }));
    assert!(matches!(event(&mut events).await,Event::Incoming{text,..} if text=="one"));
    assert!(
        timeout(Duration::from_millis(200), sock.recv(&mut [0; 256]))
            .await
            .is_err()
    );
    a.stop().await.unwrap();
}
#[tokio::test]
async fn conflict_is_explicit_and_port_is_released() {
    let cfg = Config::local("test".into());
    let (a, _) = session(cfg).await;
    let pinned = || Config {
        bind: a.addr(),
        ..Config::local("other".into())
    };
    assert!(matches!(start(pinned(), |_| {}).await, Err(Error::Busy)));
    a.stop().await.unwrap();
    start(pinned(), |_| {}).await.unwrap().stop().await.unwrap();
}

#[tokio::test]
async fn address_reuse_marks_old_contact_offline_and_refuses_stale_send() {
    let sock = raw().await;
    let (node, mut events) = session(Config::local("测试".into())).await;
    sock.send_to(b"1:1:alice:pc:3:Alice", node.addr())
        .await
        .unwrap();
    assert!(matches!(event(&mut events).await,Event::Online{peer} if peer.user=="alice"));
    sock.send_to(b"1:2:bob:pc:3:Bob", node.addr())
        .await
        .unwrap();
    assert!(matches!(event(&mut events).await, Event::Offline { .. }));
    assert!(matches!(event(&mut events).await,Event::Online{peer} if peer.user=="bob"));
    assert!(matches!(
        node.send_checked(addr(&sock), "alice".into(), "pc".into(), "old".into())
            .await,
        Err(Error::Offline)
    ));
    node.send_checked(addr(&sock), "bob".into(), "pc".into(), "new".into())
        .await
        .unwrap();
    assert!(receive(&sock).await.0.ends_with(b":288:new\0"));
    node.stop().await.unwrap();
}

#[tokio::test]
async fn replies_negotiate_and_plain_clients_get_only_readable_text() {
    let (b, mut rb) = session(Config::local("B".into())).await;
    let mut cfg = Config::local("A".into());
    cfg.targets.push(b.addr());
    let (a, mut ra) = session(cfg).await;
    a.discover().await.unwrap();
    let Event::Online { peer: p } = event(&mut ra).await else {
        panic!()
    };
    assert!(p.replies);
    event(&mut rb).await;
    let q = utalk_core::Quote {
        packet: 34,
        mine: false,
        excerpt: "问题".into(),
        local: Some(51),
    };
    a.reply(p.addr, p.user, p.host, "答复🙂".into(), q.clone())
        .await
        .unwrap();
    assert!(matches!(
        event(&mut ra).await,
        Event::Reply { outgoing: true, .. }
    ));
    let Event::Reply {
        quote,
        text,
        outgoing,
        ..
    } = event(&mut rb).await
    else {
        panic!()
    };
    assert!(quote.mine && !outgoing && quote.local.is_none());
    assert_eq!((quote.packet, text.as_str()), (34, "答复🙂"));
    assert!(matches!(event(&mut ra).await, Event::Delivered { .. }));
    let sock = raw().await;
    sock.send_to(b"1@shiyeline:5:u:h:3:test\0g\0", a.addr())
        .await
        .unwrap();
    let Event::Online { peer: p } = event(&mut ra).await else {
        panic!()
    };
    assert!(!p.replies);
    assert!(
        a.reply(
            p.addr,
            p.user.clone(),
            p.host.clone(),
            "🙂".into(),
            q.clone()
        )
        .await
        .is_err()
    );
    a.reply(p.addr, p.user, p.host, "收到".into(), q)
        .await
        .unwrap();
    let mut buf = [0; 1024];
    let n = sock.recv(&mut buf).await.unwrap();
    assert_eq!(buf[..n].iter().filter(|&&v| v == 0).count(), 1);
    let packet = IpMsg::new("x", "y").unwrap().decode(&buf[..n]).unwrap();
    assert_eq!(
        packet.body,
        Body::Text {
            content: "> 问题\n收到".into(),
            receipt: true
        }
    );
    a.stop().await.unwrap();
    b.stop().await.unwrap();
}
