use super::{FileMeta, Job, Stage};
use crate::{Addr, Config, Engine, Event, IpMsg, classic};
use std::{io, net::Ipv4Addr, sync::Arc};
use tokio::sync::oneshot;
use uuid::Uuid;

// No sockets or background select loop. The test controls when completed
// tasks are taken from the real transfer JoinSet.
pub(super) fn engine() -> Engine {
    Engine {
        cfg: Config::local("tests".into()),
        codec: Arc::new(IpMsg::new("tests", "loopback").unwrap()),
        discovery: crate::engine::Discovery::new(
            0,
            Default::default(),
            classic::Recovery::new(None, classic::Role::Legacy),
        ),
        diagnostics: Default::default(),
        security: Default::default(),
        groups: Default::default(),
        socket: None,
        faulty: Default::default(),
        pool: Default::default(),
        peers: Default::default(),
        messaging: Default::default(),
        emit: Box::new(|_| {}),
    }
}

fn invite(engine: &mut Engine, uid: Uuid, packet: u64) {
    let file = FileMeta {
        id: 1,
        name: "test.txt".into(),
        size: 1,
        modified: 0,
        image: false,
    };
    engine.invite_with_id(
        uid,
        Addr::new(Ipv4Addr::LOCALHOST, 4000),
        packet,
        file,
        None,
        None,
    );
}

#[tokio::test]
async fn completed_job_cannot_end_a_retry_with_the_same_uid() {
    let mut engine = engine();
    let id = Uuid::new_v4();
    let uid = id.to_string();
    invite(&mut engine, id, 10);
    let old = uid.clone();
    let (done, finished) = oneshot::channel();
    engine.enqueue(old.clone(), async move {
        done.send(()).unwrap();
        Job::Done(old, Ok(None))
    });
    // No await after send on this single-thread runtime. The first task
    // has finished, but the actor has not yet joined it.
    finished.await.unwrap();
    assert!(
        engine.pool.active[&uid]
            .task
            .as_ref()
            .unwrap()
            .is_finished()
    );
    engine.end(&uid, Stage::Cancelled, None);

    invite(&mut engine, id, 11);
    let (release, wait) = oneshot::channel();
    let new = uid.clone();
    engine.enqueue(new.clone(), async move {
        wait.await.unwrap();
        Job::Done(new, Ok(None))
    });
    let stale = engine.pool.jobs.join_next().await.unwrap().unwrap();
    engine.job(stale).await;
    assert!(
        engine.pool.active.contains_key(&uid),
        "stale completion ended the retry"
    );
    assert_eq!(engine.pool.active[&uid].item.packet, 11);
    release.send(()).unwrap();
    let current = engine.pool.jobs.join_next().await.unwrap().unwrap();
    engine.job(current).await;
    assert!(!engine.pool.active.contains_key(&uid));
}

#[tokio::test]
async fn stale_downloads_cannot_publish_or_overwrite_an_unstarted_retry() {
    let mut engine = engine();
    let id = Uuid::new_v4();
    let uid = id.to_string();
    invite(&mut engine, id, 11);
    let dir = tempfile::tempdir().unwrap();
    let temp = tempfile::NamedTempFile::new_in(dir.path())
        .unwrap()
        .into_temp_path();
    for job in [
        Job::Done(uid.clone(), Ok(Some(temp))),
        Job::CachedImage(uid.clone(), dir.path().join("old.png"), 42),
        Job::NativeDownload(uid.clone(), Err(io::ErrorKind::TimedOut.into())),
        Job::FolderDownload(uid.clone(), Err(io::ErrorKind::TimedOut.into())),
    ] {
        engine.pool.jobs.spawn(async move { job });
        let stale = engine.pool.jobs.join_next().await.unwrap().unwrap();
        engine.job(stale).await;
        let item = &engine.pool.active[&uid].item;
        assert_eq!(item.stage, Stage::Waiting);
        assert_eq!(item.file.name, "test.txt");
        assert!(item.path.is_none());
    }
    assert_eq!(dir.path().read_dir().unwrap().count(), 0);
}

#[tokio::test]
async fn interruption_cancels_failed_transfers_but_preserves_completed_files() {
    let mut engine = engine();
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    engine.emit = Box::new(move |event| tx.send(event).unwrap());
    for (outcome, expected) in [
        (Stage::Failed, Stage::Cancelled),
        (Stage::Completed, Stage::Completed),
    ] {
        let id = Uuid::new_v4();
        let uid = id.to_string();
        invite(&mut engine, id, 12);
        engine.pool.active.get_mut(&uid).unwrap().item.interrupted = true;
        engine.end(&uid, outcome, None);
        engine.end(&uid, Stage::Cancelled, None);
        let Event::Transfer { item } = rx.try_recv().unwrap() else {
            panic!("expected terminal transfer")
        };
        assert_eq!(item.stage, expected);
        assert_eq!(item.interrupted, expected == Stage::Cancelled);
        assert!(rx.is_empty(), "one terminal event per attempt");
    }
}

#[tokio::test]
async fn slow_destination_probe_never_cancels_a_new_invitation() {
    let mut engine = engine();
    let id = Uuid::new_v4();
    let uid = id.to_string();
    invite(&mut engine, id, 40);
    let original = engine.pool.destination(&uid).unwrap();
    engine.end(&uid, Stage::Cancelled, None);
    invite(&mut engine, id, 41);
    let _new = engine.pool.destination(&uid).unwrap();
    let choice = super::acceptance::Acceptance {
        uid: uid.clone(),
        dir: Default::default(),
        name: None,
        policy: super::Conflict::Skip,
        checked: Some((original.attempt, true)),
    };
    assert!(matches!(
        engine.accept_file(choice).await,
        Err(crate::Error::Inactive)
    ));
    assert_eq!(engine.pool.active[&uid].item.packet, 41);
    assert_eq!(engine.pool.active[&uid].item.stage, Stage::Waiting);
}

#[tokio::test]
async fn panicked_stream_task_fails_its_transfer_and_frees_the_slot() {
    let mut engine = engine();
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    engine.emit = Box::new(move |event| tx.send(event).unwrap());
    let id = Uuid::new_v4();
    let uid = id.to_string();
    invite(&mut engine, id, 13);
    async fn boom() -> Job {
        panic!("stream task panicked on purpose")
    }
    let task = engine.pool.jobs.spawn(boom());
    let active = engine.pool.active.get_mut(&uid).unwrap();
    active.item.stage = Stage::Transferring;
    active.task = Some(task);
    let Err(error) = engine.pool.jobs.join_next().await.unwrap() else {
        panic!("expected a panicked task")
    };
    engine.job_lost(error);
    assert!(!engine.pool.active.contains_key(&uid));
    let Event::Transfer { item } = rx.try_recv().unwrap() else {
        panic!("expected terminal transfer")
    };
    assert_eq!(item.stage, Stage::Failed);
}

mod receive_again {
    use super::engine;
    use crate::{
        Addr, Error, Event, Stage, Transfer, classic::streams as tcp, nwt_codec as codec,
        transfer::GroupShare,
    };
    use md5::{Digest, Md5};
    use std::{
        io,
        net::Ipv4Addr,
        time::{Duration, UNIX_EPOCH},
    };
    use tokio::{net::TcpListener, sync::mpsc};

    const DEVICE: &str = "cccccccccccccccccccccccccccccccc";
    const FID: u64 = 0x1_2345_6789;
    const PNG: &str = "89504e470d0a1a0a0000000d4948445200000001000000010804000000b51c0c020000000b4944415478da6364f80f00010501012718e3660000000049454e44ae426082";

    fn transfer(rx: &mut mpsc::UnboundedReceiver<Event>) -> Option<Transfer> {
        match rx.try_recv() {
            Ok(Event::Transfer { item }) => Some(item),
            Ok(_) => transfer(rx),
            Err(_) => None,
        }
    }

    /// The card a broken first download leaves behind.
    fn failed(engine: &mut crate::Engine, port: u16, digest: [u8; 16]) -> Transfer {
        let offer = codec::Offer {
            task: 41,
            fid: FID,
            name: format!("图片-{FID}.png"),
            size: 0,
            digest: Some(digest),
        };
        let addr = Addr::new(Ipv4Addr::LOCALHOST, 2425);
        let item = engine.native_item(addr, DEVICE.into(), port, offer);
        engine
            .pool
            .active
            .get_mut(&item.uid)
            .unwrap()
            .item
            .native_image = Some(utalk_domain::NativeImage::new(DEVICE, FID, digest));
        engine.fail_io(&item.uid, io::ErrorKind::ConnectionReset.into());
        item
    }

    #[tokio::test]
    async fn a_failed_native_image_is_received_again_on_the_same_card() {
        let mut engine = engine();
        let (tx, mut rx) = mpsc::unbounded_channel();
        engine.emit = Box::new(move |event| tx.send(event).unwrap());
        let png = hex::decode(PNG).unwrap();
        let digest: [u8; 16] = Md5::digest(&png).into();
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let first = failed(&mut engine, port, digest);
        let failed = transfer(&mut rx).unwrap();
        assert_eq!(failed.uid, first.uid);
        assert_eq!(failed.stage, Stage::Failed);
        // The card offers 重新接收 instead of asking for a resend.
        assert_eq!(failed.detail.as_deref(), Some("连接已中断"));
        assert!(failed.native_image.is_some());

        let source = tempfile::tempdir().unwrap();
        let path = source.path().join("sent.png");
        std::fs::write(&path, &png).unwrap();
        let modified = std::fs::metadata(&path)
            .unwrap()
            .modified()
            .unwrap()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs();
        let sender = tokio::spawn(async move {
            let (stream, fid) = tcp::request(listener.accept().await.unwrap().0)
                .await
                .unwrap();
            assert_eq!(fid, FID);
            let file = tokio::fs::File::open(&path).await.unwrap();
            let size = png_len();
            tcp::upload(stream, file, fid, size, modified, Default::default())
                .await
                .unwrap();
        });
        let dir = tempfile::tempdir().unwrap();
        engine
            .receive_again(failed.clone(), port, dir.path().to_owned())
            .unwrap();
        let receiving = transfer(&mut rx).unwrap();
        assert_eq!(receiving.uid, failed.uid);
        assert_eq!(receiving.stage, Stage::Transferring);
        assert_eq!(receiving.native_image, failed.native_image);
        // A second request while the first runs is refused.
        assert!(matches!(
            engine.receive_again(failed.clone(), port, dir.path().to_owned()),
            Err(Error::Inactive)
        ));
        let job = tokio::time::timeout(Duration::from_secs(10), engine.pool.jobs.join_next())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        engine.job(job).await;
        sender.await.unwrap();
        let done = transfer(&mut rx).unwrap();
        assert_eq!(
            (done.uid.as_str(), done.stage),
            (failed.uid.as_str(), Stage::Completed)
        );
        assert_eq!(done.file.name, format!("图片-{FID}.png"));
        assert_eq!(done.file.size, png_len());
        assert_eq!(std::fs::read(done.path.unwrap()).unwrap(), png);
        assert!(engine.pool.active.is_empty());
    }

    fn png_len() -> u64 {
        PNG.len() as u64 / 2
    }

    #[tokio::test]
    async fn a_sender_that_closes_without_metadata_no_longer_has_the_image() {
        let mut engine = engine();
        let (tx, mut rx) = mpsc::unbounded_channel();
        engine.emit = Box::new(move |event| tx.send(event).unwrap());
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        let port = listener.local_addr().unwrap().port();
        failed(&mut engine, port, [7; 16]);
        let failed = transfer(&mut rx).unwrap();
        // 内网通 closes the connection for a file ID it no longer knows.
        let sender = tokio::spawn(async move {
            let (stream, fid) = tcp::request(listener.accept().await.unwrap().0)
                .await
                .unwrap();
            assert_eq!(fid, FID);
            drop(stream);
        });
        let dir = tempfile::tempdir().unwrap();
        engine
            .receive_again(failed.clone(), port, dir.path().to_owned())
            .unwrap();
        assert_eq!(transfer(&mut rx).unwrap().stage, Stage::Transferring);
        let job = tokio::time::timeout(Duration::from_secs(10), engine.pool.jobs.join_next())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        engine.job(job).await;
        sender.await.unwrap();
        let gone = transfer(&mut rx).unwrap();
        assert_eq!(
            (gone.uid.as_str(), gone.stage),
            (failed.uid.as_str(), Stage::Failed)
        );
        assert_eq!(
            gone.detail.as_deref(),
            Some("对方已无法提供，请让对方重新发送")
        );
        assert_eq!(
            gone.failure,
            Some(utalk_domain::TransferFailure::Unavailable)
        );
        // The card no longer offers 重新接收.
        assert!(gone.native_image.is_none());
        assert_eq!(dir.path().read_dir().unwrap().count(), 0);
    }

    #[tokio::test]
    async fn only_a_failed_incoming_direct_image_is_received_again() {
        let mut engine = engine();
        let (tx, mut rx) = mpsc::unbounded_channel();
        engine.emit = Box::new(move |event| tx.send(event).unwrap());
        failed(&mut engine, 9, [7; 16]);
        let failed = transfer(&mut rx).unwrap();
        let refused = |change: fn(&mut Transfer)| {
            let mut item = failed.clone();
            change(&mut item);
            item
        };
        for item in [
            refused(|t| t.native_image = None),
            refused(|t| t.outgoing = true),
            refused(|t| t.folder = true),
            refused(|t| t.file.image = false),
            refused(|t| t.stage = Stage::Completed),
            refused(|t| t.stage = Stage::Rejected),
            refused(|t| t.stage = Stage::Waiting),
            refused(|t| t.native_image.as_mut().unwrap().digest = "zz".into()),
            refused(|t| {
                t.group_share = Some(Box::new(GroupShare {
                    durable: false,
                    auto_until: 0,
                    plan: None,
                    repeated: false,
                    room: "r".into(),
                    member: DEVICE.into(),
                    ticket: None,
                    post: "p".into(),
                    resume_dir: None,
                }))
            }),
        ] {
            let result = engine.receive_again(item.clone(), 9, Default::default());
            assert!(matches!(result, Err(Error::Room(_))), "{item:?}");
        }
        // A retransmitted offer already receiving the same file ID wins.
        let offer = codec::Offer {
            task: 42,
            fid: FID,
            name: "again.png".into(),
            size: 0,
            digest: Some([7; 16]),
        };
        engine.native_item(failed.addr, DEVICE.into(), 9, offer);
        assert!(matches!(
            engine.receive_again(failed.clone(), 9, Default::default()),
            Err(Error::Room("该图片正在接收"))
        ));
        assert!(transfer(&mut rx).is_none());
        assert_eq!(engine.pool.active.len(), 1);
        // A peer without a live 内网通 route cannot be asked at all.
        assert!(matches!(
            engine.retry_native_image(failed, Default::default()),
            Err(Error::Offline)
        ));
    }
}

mod serve_again {
    use super::engine;
    use crate::{Addr, classic::streams as tcp, transfer::classic::Served};
    use md5::{Digest, Md5};
    use std::{io, net::Ipv4Addr, path::Path, time::UNIX_EPOCH};
    use tokio::net::TcpListener;

    const PNG: &str = "89504e470d0a1a0a0000000d4948445200000001000000010804000000b51c0c020000000b4944415478da6364f80f00010501012718e3660000000049454e44ae426082";

    fn sent(path: &Path, ip: Ipv4Addr) -> Served {
        let bytes = std::fs::read(path).unwrap();
        let modified = std::fs::metadata(path)
            .unwrap()
            .modified()
            .unwrap()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs();
        Served {
            ip,
            fid: 5,
            path: path.to_owned(),
            size: bytes.len() as u64,
            modified,
            digest: Md5::digest(&bytes).into(),
        }
    }

    /// One pull by the 内网通 receiver at 127.0.0.1, answered by the engine.
    async fn pull(engine: &mut crate::Engine, fid: u64, digest: [u8; 16]) -> io::Result<Vec<u8>> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        let addr = Addr::new(Ipv4Addr::LOCALHOST, listener.local_addr().unwrap().port());
        let dir = tempfile::tempdir().unwrap();
        let receiver = tokio::spawn({
            let dir = dir.path().to_owned();
            async move {
                tcp::download(
                    Ipv4Addr::LOCALHOST,
                    addr,
                    &dir,
                    fid,
                    0,
                    Some(digest),
                    Default::default(),
                )
                .await
                .and_then(|d| std::fs::read(&d.path))
            }
        });
        let (stream, requested) = tcp::request(listener.accept().await.unwrap().0)
            .await
            .unwrap();
        engine.serve_native(stream, requested);
        while let Some(done) = engine.pool.jobs.join_next().await {
            engine.job(done.unwrap()).await;
        }
        receiver.await.unwrap()
    }

    #[tokio::test]
    async fn a_sent_native_image_is_served_again_only_while_it_matches() {
        let mut engine = engine();
        let png = hex::decode(PNG).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sent.png");
        std::fs::write(&path, &png).unwrap();
        let served = sent(&path, Ipv4Addr::LOCALHOST);
        let digest = served.digest;
        // Another address is never answered with this image.
        engine.pool.served.push_back(Served {
            ip: Ipv4Addr::new(192, 0, 2, 9),
            ..served.clone()
        });
        assert!(pull(&mut engine, 5, digest).await.is_err());
        engine.pool.served.clear();
        engine.pool.served.push_back(served);
        assert_eq!(pull(&mut engine, 5, digest).await.unwrap(), png);
        // Unknown file IDs close without metadata, like 内网通.
        assert!(pull(&mut engine, 6, digest).await.is_err());
        // Same size, different bytes: no longer what was sent.
        let mut changed = png.clone();
        *changed.last_mut().unwrap() ^= 1;
        std::fs::write(&path, &changed).unwrap();
        assert!(pull(&mut engine, 5, digest).await.is_err());
        std::fs::remove_file(&path).unwrap();
        assert!(pull(&mut engine, 5, digest).await.is_err());
        assert!(engine.pool.active.is_empty());
    }

    #[tokio::test]
    async fn only_finished_direct_images_are_kept_for_another_pull() {
        let mut engine = engine();
        let addr = Addr::new(Ipv4Addr::LOCALHOST, 2425);
        let offer = |fid| crate::nwt_codec::Offer {
            task: fid,
            fid,
            name: "sent.png".into(),
            size: 0,
            digest: Some([3; 16]),
        };
        for (fid, stage, room) in [
            (1, crate::Stage::Completed, false),
            (2, crate::Stage::Expired, false),
            (3, crate::Stage::Failed, false),
            (4, crate::Stage::Completed, true),
        ] {
            let item = engine.native_item(addr, "c".repeat(32), 9, offer(fid));
            let a = engine.pool.active.get_mut(&item.uid).unwrap();
            a.item.outgoing = true;
            a.item.path = Some("/sent.png".into());
            if room {
                engine
                    .groups
                    .files
                    .insert(item.uid.clone(), ("room".into(), "c".repeat(32)));
            }
            engine.end(&item.uid, stage, None);
        }
        let mut kept: Vec<u64> = engine.pool.served.iter().map(|s| s.fid).collect();
        kept.sort();
        assert_eq!(kept, [1, 2]);
    }
}

// An interrupted incoming group card remembers where its checkpoint is, so
// 继续 can receive into the same directory. Nothing kept, nothing recorded.
#[test]
fn an_interrupted_group_card_keeps_its_checkpoint_directory() {
    use utalk_domain::GroupShare;
    let mut engine = engine();
    let meta = FileMeta {
        name: "a.bin".into(),
        size: 9000,
        id: 0,
        image: false,
        modified: 0,
    };
    let mut item = engine.invite(Addr::new(Ipv4Addr::LOCALHOST, 2425), 3, meta, None, None);
    item.group_share = Some(Box::new(GroupShare {
        durable: false,
        auto_until: 0,
        plan: None,
        repeated: false,
        room: "r".into(),
        member: "m".into(),
        ticket: Some("t".into()),
        post: "p".into(),
        resume_dir: None,
    }));
    let dir = std::path::PathBuf::from("/downloads/uTalk");
    let a = engine.pool.active.get_mut(&item.uid).unwrap();
    a.item = item;
    a.save_dir = Some(dir.clone());
    let snapshot = |a: &super::Active, stage| {
        a.terminal_snapshot(stage, None)
            .group_share
            .unwrap()
            .resume_dir
    };
    assert_eq!(snapshot(a, Stage::Failed), None);
    a.count.saved(4096);
    assert_eq!(snapshot(a, Stage::Failed), Some(dir.clone()));
    assert_eq!(snapshot(a, Stage::Completed), None);
    a.item.outgoing = true;
    assert_eq!(snapshot(a, Stage::Failed), None);
}
