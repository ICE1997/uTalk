use super::{FileMeta, Job, Stage};
use crate::{Addr, Config, Engine, Event, IpMsg, classic};
use std::{io, net::Ipv4Addr, sync::Arc};
use tokio::sync::oneshot;
use uuid::Uuid;

// No sockets or background select loop. The test controls when completed
// tasks are taken from the real transfer JoinSet.
fn engine() -> Engine {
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
