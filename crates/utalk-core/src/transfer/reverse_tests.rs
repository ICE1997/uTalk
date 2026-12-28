//! 内网通 reverse file connections against a fake peer on loopback. The
//! engine has no ENet worker here: the 1019 a receiver queues is captured
//! by the fallback's `ask`, and a sender's 1019 is fed in directly.
use super::{
    Counter,
    classic::Served,
    completion_tests::engine,
    reverse::{self, Fallback},
};
use crate::{Addr, Peer, classic::streams as tcp};
use md5::{Digest, Md5};
use std::{net::Ipv4Addr, path::Path, time::UNIX_EPOCH};
use tokio::{
    io::AsyncWriteExt,
    net::{TcpListener, TcpStream},
    sync::oneshot,
    time::Instant,
};
use utalk_protocol::nwt::stream::file;

const IP: Ipv4Addr = Ipv4Addr::LOCALHOST;
const PNG: &str = "89504e470d0a1a0a0000000d4948445200000001000000010804000000b51c0c020000000b4944415478da6364f80f00010501012718e3660000000049454e44ae426082";

fn modified(path: &Path) -> u64 {
    std::fs::metadata(path)
        .unwrap()
        .modified()
        .unwrap()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs()
}

async fn drain(engine: &mut crate::Engine) {
    while let Some(done) = engine.pool.jobs.join_next().await {
        engine.job(done.unwrap()).await;
    }
}

// uTalk sent an image. 内网通 cannot reach our file port, asks with 1019
// and waits on its reverse port for our kind 100 hello.
#[tokio::test]
async fn a_reverse_request_dials_the_receiver_and_serves_its_request() {
    let mut engine = engine();
    let png = hex::decode(PNG).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("sent.png");
    std::fs::write(&path, &png).unwrap();
    let digest: [u8; 16] = Md5::digest(&png).into();
    let addr = Addr::new(IP, 2425);
    let listener = TcpListener::bind((IP, 0)).await.unwrap();
    let mut peer = Peer::nwt_device(addr);
    peer.native_info.file_reverse_port = Some(listener.local_addr().unwrap().port());
    engine.peers.observe(peer, Instant::now());

    // Nothing to serve to this IP: no dial.
    engine.reverse_file(addr, 77, false);
    assert!(engine.pool.jobs.is_empty());

    engine.pool.served.push_back(Served {
        ip: IP,
        fid: 5,
        path: path.clone(),
        size: png.len() as u64,
        modified: modified(&path),
        digest,
    });
    engine.reverse_file(addr, 77, false);
    assert_eq!(engine.pool.jobs.len(), 1);
    let save = tempfile::tempdir().unwrap();
    let receiver = tokio::spawn({
        let save = save.path().to_owned();
        async move {
            let (stream, _) = listener.accept().await.unwrap();
            // The hello is what the receiver's listener dispatches on.
            let (stream, request) = tcp::incoming(stream).await.unwrap();
            assert!(matches!(request, tcp::Request::Reverse(77)));
            let open = async { Ok(stream) };
            tcp::download_via(open, &save, 5, 0, Some(digest), Counter::default())
                .await
                .map(|d| std::fs::read(&d.path).unwrap())
        }
    });
    drain(&mut engine).await;
    assert_eq!(receiver.await.unwrap().unwrap(), png);

    // A peer that published no reverse port is never dialed.
    let mut quiet = Peer::nwt_device(addr);
    quiet.native_info.file_reverse_port = None;
    engine.peers.observe(quiet, Instant::now());
    engine.reverse_file(addr, 78, false);
    assert!(engine.pool.jobs.is_empty());
}

// 内网通 offered a file. Its file port refuses us, so we send 1019 with our
// own task number and accept its hello on our file listener.
#[tokio::test]
async fn a_refused_pull_asks_the_sender_to_dial_back() {
    let mut engine = engine();
    let data: Vec<u8> = (0..70_000u32).map(|i| (i % 251) as u8).collect();
    let src = tempfile::tempdir().unwrap();
    let path = src.path().join("offer.bin");
    std::fs::write(&path, &data).unwrap();
    let ours = TcpListener::bind((IP, 0)).await.unwrap();
    let refused = {
        let l = std::net::TcpListener::bind((IP, 0)).unwrap();
        l.local_addr().unwrap().port()
    };
    let (asked, task) = oneshot::channel();
    let fallback = Fallback {
        reverse: engine.pool.reverse.clone(),
        ip: IP,
        ask: Box::new(move |task| asked.send(task).is_ok()),
        diagnostics: engine.diagnostics.clone(),
    };
    let save = tempfile::tempdir().unwrap();
    let size = data.len() as u64;
    let download = tokio::spawn({
        let save = save.path().to_owned();
        async move {
            let open = reverse::connect(IP, Addr::new(IP, refused), Some(fallback));
            tcp::download_via(open, &save, 9, size, None, Counter::default())
                .await
                .map(|d| std::fs::read(&d.path).unwrap())
        }
    });
    let task = task.await.unwrap();
    assert_ne!(task, 0);

    // A hello naming another task is dropped and the ticket stays.
    let mut stray = TcpStream::connect(ours.local_addr().unwrap())
        .await
        .unwrap();
    stray.write_all(&file::hello(task + 1)).await.unwrap();
    let (stream, _) = ours.accept().await.unwrap();
    engine.pool.native_header(stream, IP, false);
    drain(&mut engine).await;
    assert!(engine.pool.reverse.expects(IP));
    // A connection from another IP is not even read.
    let _client = TcpStream::connect(ours.local_addr().unwrap())
        .await
        .unwrap();
    let (other, _) = ours.accept().await.unwrap();
    engine
        .pool
        .native_header(other, Ipv4Addr::new(192, 0, 2, 9), false);
    assert!(engine.pool.jobs.is_empty());

    let mut tcp = TcpStream::connect(ours.local_addr().unwrap())
        .await
        .unwrap();
    tcp.write_all(&file::hello(task)).await.unwrap();
    let (stream, _) = ours.accept().await.unwrap();
    engine.pool.native_header(stream, IP, false);
    drain(&mut engine).await;
    assert!(!engine.pool.reverse.expects(IP));
    // From here the sender answers as on a direct connection.
    let (tcp, fid) = tcp::request(tcp).await.unwrap();
    assert_eq!(fid, 9);
    let source = tokio::fs::File::open(&path).await.unwrap();
    tcp::upload(tcp, source, 9, size, modified(&path), Counter::default())
        .await
        .unwrap();
    assert_eq!(download.await.unwrap().unwrap(), data);
}

// Without a reverse route the connect error is unchanged.
#[tokio::test]
async fn a_refused_pull_without_a_reverse_port_fails_as_before() {
    let refused = {
        let l = std::net::TcpListener::bind((IP, 0)).unwrap();
        l.local_addr().unwrap().port()
    };
    let error = reverse::connect(IP, Addr::new(IP, refused), None)
        .await
        .unwrap_err();
    assert_eq!(error.kind(), std::io::ErrorKind::ConnectionRefused);
    // An `ask` that cannot queue 1019 reports the same error at once.
    let engine = engine();
    let fallback = Fallback {
        reverse: engine.pool.reverse.clone(),
        ip: IP,
        ask: Box::new(|_| false),
        diagnostics: engine.diagnostics.clone(),
    };
    let error = reverse::connect(IP, Addr::new(IP, refused), Some(fallback))
        .await
        .unwrap_err();
    assert_eq!(error.kind(), std::io::ErrorKind::ConnectionRefused);
    assert!(!engine.pool.reverse.expects(IP));
}
