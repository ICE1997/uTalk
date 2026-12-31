//! uTalk dial-backs on loopback. The engines have no IPMsg loop here: the
//! tests accept their TCP connections and drain their jobs by hand.
use super::*;
use crate::{Peer, transfer::completion_tests::engine};
use std::{net::Ipv4Addr, sync::Arc, time::Duration};
use tokio::{
    net::{TcpListener, UdpSocket},
    time::Instant,
};
use utalk_protocol::{Client, Codec, FileMeta, IpMsg};

const IP: Ipv4Addr = Ipv4Addr::LOCALHOST;

fn utalk(addr: Addr, user: &str, host: &str, key: &Identity) -> Peer {
    let mut p = Peer::nwt_device(addr);
    p.client = Client::IpMsg;
    p.discovery_only = false;
    p.charset = Charset::Utf8;
    p.user = user.into();
    p.host = host.into();
    p.fingerprint = Some(key.fingerprint());
    p.folders = true;
    p.resume = true;
    p.reverse = true;
    p
}

async fn drain(engine: &mut Engine) {
    while let Some(job) = engine.security.jobs.join_next().await {
        engine.secure_job(job.unwrap()).await;
    }
}

/// Open a secure connection to `listener` as `id`, hand the accepted end to
/// `engine` and let it read `message`.
async fn hello(engine: &mut Engine, listener: &TcpListener, id: &Identity, message: &[u8]) {
    let client = TcpStream::connect(listener.local_addr().unwrap())
        .await
        .unwrap();
    let (server, _) = listener.accept().await.unwrap();
    engine.accept(server);
    let to = engine.security.identity.as_ref().unwrap().fingerprint();
    let _open = Channel::request(client, id, &to, message).await.unwrap();
    drain(engine).await;
}

// We receive. The sender's port refuses us, so we ask by UDP and take the
// first dial-back that presents the sender's key and our ticket.
#[tokio::test]
async fn a_refused_pull_asks_a_utalk_sender_to_dial_back() {
    let receiver = Identity::generate().unwrap();
    let sender = Identity::generate().unwrap();
    let mut engine = engine();
    engine.security.identity = Some(receiver.clone());
    engine.socket = Some(Arc::new(UdpSocket::bind((IP, 0)).await.unwrap()));
    // Its UDP port answers; nothing listens on the same TCP port.
    let udp = UdpSocket::bind((IP, 0)).await.unwrap();
    let addr = Addr::new(IP, udp.local_addr().unwrap().port());
    let codec = IpMsg::new("sender", "s-host").unwrap();
    let mut peer = utalk(addr, "sender", "s-host", &sender);
    peer.reverse = false;
    engine.peers.observe(peer.clone(), Instant::now());
    assert!(
        engine
            .secure_pull(addr, 31, 1)
            .unwrap()
            .unwrap()
            .fallback
            .is_none()
    );
    peer.reverse = true;
    engine.peers.observe(peer, Instant::now());

    let route = engine.secure_pull(addr, 31, 1).unwrap().unwrap();
    assert!(route.fallback.is_some());
    let pulled = tokio::spawn(async move { pull(IP, addr, b"GET", route).await });
    let mut buf = vec![0; 2048];
    let (n, _) = timeout(Duration::from_secs(5), udp.recv_from(&mut buf))
        .await
        .unwrap()
        .unwrap();
    let asked = codec.decode(&buf[..n]).unwrap();
    let Body::Reverse {
        packet: 31,
        file: 1,
        ticket,
    } = asked.body
    else {
        panic!("{:?}", asked.body)
    };

    let ours = TcpListener::bind((IP, 0)).await.unwrap();
    let back = |ticket| {
        codec
            .encode(
                5,
                &Body::Reverse {
                    packet: 31,
                    file: 1,
                    ticket,
                },
                Charset::Utf8,
            )
            .unwrap()
    };
    // Another key, or the right key with another ticket: dropped.
    let stranger = Identity::generate().unwrap();
    hello(&mut engine, &ours, &stranger, &back(ticket)).await;
    hello(&mut engine, &ours, &sender, &back(ticket + 1)).await;
    assert!(engine.security.reverse.expects(IP));

    let client = TcpStream::connect(ours.local_addr().unwrap())
        .await
        .unwrap();
    let (server, _) = ours.accept().await.unwrap();
    engine.accept(server);
    let mut theirs = Channel::request(client, &sender, &receiver.fingerprint(), &back(ticket))
        .await
        .unwrap();
    drain(&mut engine).await;
    assert!(!engine.security.reverse.expects(IP));
    // The pull's request goes out on the sender's connection.
    assert_eq!(theirs.read(16).await.unwrap(), b"GET");
    let mut ours = pulled.await.unwrap().unwrap();
    theirs.send(b"data").await.unwrap();
    assert_eq!(ours.read(16).await.unwrap(), b"data");
}

// We send. The receiver asks us to dial back: only for a file we still wait
// to send to that address, from the peer we hold there. Its GetFile on our
// connection is then served as if it had connected.
#[tokio::test]
async fn a_utalk_sender_dials_back_only_for_a_waiting_pull() {
    let (s_id, r_id) = (Identity::generate().unwrap(), Identity::generate().unwrap());
    let (mut sender, mut receiver) = (engine(), engine());
    sender.security.identity = Some(s_id.clone());
    receiver.security.identity = Some(r_id.clone());
    let listener = TcpListener::bind((IP, 0)).await.unwrap();
    let to = Addr::new(IP, listener.local_addr().unwrap().port());
    let codec = IpMsg::new("receiver", "r-host").unwrap();
    sender
        .peers
        .observe(utalk(to, "receiver", "r-host", &r_id), Instant::now());
    // The engines share one codec, so the sender signs as tests@loopback.
    receiver.peers.observe(
        utalk(Addr::new(IP, 9), "tests", "loopback", &s_id),
        Instant::now(),
    );

    let data: Vec<u8> = (0..70_000u32).map(|i| (i % 251) as u8).collect();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("a.bin");
    std::fs::write(&path, &data).unwrap();
    let meta = FileMeta {
        id: 1,
        name: "a.bin".into(),
        size: data.len() as u64,
        modified: 0,
        image: false,
    };
    let file = tokio::fs::File::open(&path).await.unwrap();
    let uid = uuid::Uuid::new_v4();
    sender.invite_with_id(uid, to, 31, meta, Some((file.into(), path)), None);

    // Another packet, another sender name, or a peer without reverse/1.
    sender.dial_back(to, "receiver", "r-host", 32, 1, 7);
    sender.dial_back(to, "someone", "r-host", 31, 1, 7);
    let mut old = utalk(to, "receiver", "r-host", &r_id);
    old.reverse = false;
    sender.peers.observe(old, Instant::now());
    sender.dial_back(to, "receiver", "r-host", 31, 1, 7);
    assert!(sender.security.jobs.is_empty());
    sender
        .peers
        .observe(utalk(to, "receiver", "r-host", &r_id), Instant::now());

    let mut ticket = receiver.security.reverse.ticket(IP).unwrap();
    let Key::File(number) = ticket.key.clone() else {
        panic!()
    };
    let body = Body::Reverse {
        packet: 31,
        file: 1,
        ticket: number,
    };
    // It arrives as plaintext UDP from a secure peer and still counts.
    let asked = sender
        .codec
        .decode(&codec.encode(9, &body, Charset::Utf8).unwrap())
        .unwrap();
    sender.receive(to, asked, false).await.unwrap();
    assert_eq!(sender.security.jobs.len(), 1);

    let (stream, _) = listener.accept().await.unwrap();
    receiver.accept(stream);
    drain(&mut receiver).await;
    let Dialed::Back(mut channel) = (&mut ticket.stream).await.unwrap() else {
        panic!()
    };
    let get = Body::GetFile {
        packet: 31,
        file: 1,
        offset: 0,
    };
    channel
        .send(&codec.encode(10, &get, Charset::Utf8).unwrap())
        .await
        .unwrap();
    drain(&mut sender).await;
    let mut got = Vec::new();
    while got.len() < data.len() {
        got.extend(channel.read(u16::MAX as usize - 16).await.unwrap());
    }
    assert_eq!(got, data);
    while let Some(done) = sender.pool.jobs.join_next().await {
        sender.job(done.unwrap()).await;
    }
    assert!(
        sender
            .pool
            .active
            .get(&uid.to_string())
            .is_none_or(|a| a.item.stage == crate::Stage::Completed)
    );
}
