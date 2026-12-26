use std::{
    net::{Ipv4Addr, SocketAddrV4},
    time::Duration,
};
use tokio::{net::UdpSocket, sync::mpsc, time::timeout};
use utalk_core::{Client, Config, Event, start_with_files};
use utalk_protocol::{Body, Charset, Codec, IpMsg, Presence, nwt};

#[tokio::test]
#[ignore = "requires free UDP 9011 on two loopback addresses"]
async fn local_native_announcement_then_ipmsg_department_no_chat_before_upgrade() {
    timeout(Duration::from_secs(6), round_trip()).await.unwrap();
}

async fn round_trip() {
    let other = Ipv4Addr::new(127, 0, 0, 2);
    let native = UdpSocket::bind((other, nwt::PORT)).await.unwrap();
    let mut cfg = Config::local("甲".into());
    cfg.nwt = true;
    cfg.department = "业务部/一组".into();
    let (tx, mut rx) = mpsc::unbounded_channel();
    let node = start_with_files(cfg, move |e| {
        let _ = tx.send(e);
    })
    .await
    .unwrap();
    assert!(node.nwt_enabled());
    // A second local endpoint must still offer IPMsg when 9011 is busy.
    let mut duplicate = Config::local("乙".into());
    duplicate.nwt = true;
    let (warnings, mut notices) = mpsc::unbounded_channel();
    let fallback = start_with_files(duplicate, move |event| {
        let _ = warnings.send(event);
    })
    .await
    .unwrap();
    assert!(!fallback.nwt_enabled());
    assert!(
        matches!(notices.recv().await,Some(Event::Warning {detail}) if detail.contains("9011"))
    );
    fallback.stop().await.unwrap();
    let dest = SocketAddrV4::new(other, node.addr().port());
    let chat = UdpSocket::bind(dest).await.unwrap();
    node.set_targets(vec![dest]).await.unwrap();
    let mut buf = [0; 8193];
    let (n, from) = native.recv_from(&mut buf).await.unwrap();
    assert_eq!(n, 304);
    assert_eq!(buf[7], 1);
    let mut reply = nwt::encode(
        nwt::Presence::Answer,
        Ipv4Addr::BROADCAST,
        &[b'a'; 32],
        &[b'b'; 16],
    );
    reply[280..].fill(0);
    native.send_to(&reply, from).await.unwrap();
    let Some(Event::Online { peer }) = rx.recv().await else {
        panic!()
    };
    assert!(peer.discovery_only);
    assert_eq!(peer.nwt_uid, Some("a".repeat(32)));
    assert_eq!(peer.addr, dest);
    assert!(node.send(dest, "不可发送".into()).await.is_err());
    let (n, addr) = chat.recv_from(&mut buf).await.unwrap();
    let codec = IpMsg::new("employee", "desk").unwrap();
    assert!(
        matches!(codec.decode(&buf[..n]).unwrap().body,Body::Online{group,..} if group=="业务部/一组")
    );
    let msg = codec
        .encode(
            42,
            &Body::Online {
                kind: Presence::Answer,
                nick: "小林".into(),
                group: "总部/研发/平台".into(),
            },
            Charset::Gbk,
        )
        .unwrap();
    let mut packet = b"1@shiyeline".to_vec();
    packet.extend_from_slice(&msg[1..]);
    // Replace the IPMsg UTF-8 capability trailer with the vendor device field.
    let end = packet
        .iter()
        .enumerate()
        .filter(|(_, b)| **b == 0)
        .nth(1)
        .unwrap()
        .0;
    packet.truncate(end + 1);
    packet.extend_from_slice(&[b'A'; 32]);
    chat.send_to(&packet, addr).await.unwrap();
    assert!(matches!(rx.recv().await, Some(Event::Offline { .. })));
    let Some(Event::Online { peer }) = rx.recv().await else {
        panic!()
    };
    assert!(!peer.discovery_only);
    assert_eq!(peer.nwt_uid, Some("a".repeat(32)));
    assert_eq!(peer.client, Client::Nwt);
    assert_eq!(peer.group, "总部/研发/平台");
    node.send(dest, "可发送".into()).await.unwrap();
    node.stop().await.unwrap();
}
