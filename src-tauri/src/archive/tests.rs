use super::*;
use std::path::Path;
use utalk_domain::{Event, Peer};
use utalk_storage::journal::Journal;

async fn db_in(dir: &Path) -> History {
    let db = History::open(&dir.join("history.sqlite3")).await.unwrap();
    let peer = Peer::nwt_device("192.0.2.5:2425".parse().unwrap());
    let addr = peer.addr;
    let mut journal = Journal::new(db.clone(), None);
    journal.push(Event::Online { peer }).await.unwrap();
    journal
        .push(Event::Incoming {
            segment: 0,
            document: None,
            addr,
            id: 1,
            text: "private archive content".into(),
        })
        .await
        .unwrap();
    db
}

#[tokio::test]
async fn encrypted_snapshot_replaces_confirmed_files_and_refuses_corruption() {
    let dir = tempfile::tempdir().unwrap();
    let db = db_in(dir.path()).await;
    let path = dir.path().join("a.utbackup");
    std::fs::write(&path, b"older backup").unwrap();
    // The save panel already confirmed the overwrite.
    snapshot(&db, path.clone(), |_, _| {}).await.unwrap();
    snapshot(&db, path.clone(), |_, _| {}).await.unwrap();
    let folder = dir.path().join("folder.utbackup");
    std::fs::create_dir(&folder).unwrap();
    assert!(snapshot(&db, folder.clone(), |_, _| {}).await.is_err());
    assert!(folder.is_dir());
    let expected = db.backup().await.unwrap();
    db.expire_before(i64::MAX).await.unwrap();
    let mut progress = Vec::new();
    Source::open(&path)
        .unwrap()
        .restore(&db, |done, total| progress.push((done, total)))
        .await
        .unwrap();
    assert_eq!(expected, db.backup().await.unwrap());
    assert!(progress.len() >= 3);
    assert!(progress.windows(2).all(|pair| pair[0].0 < pair[1].0));
    assert_eq!(progress.last().unwrap().0, progress.last().unwrap().1);
    let bytes = std::fs::read(&path).unwrap();
    assert!(!bytes.windows(7).any(|b| b == b"private"));
    db.expire_before(i64::MAX).await.unwrap();
    let before = db.backup().await.unwrap();
    let mut corrupt = bytes.clone();
    *corrupt.last_mut().unwrap() ^= 1;
    for bad in [
        &bytes[..bytes.len() / 2],
        &corrupt,
        &[bytes.as_slice(), b"!"].concat(),
    ] {
        std::fs::write(&path, bad).unwrap();
        if let Ok(source) = Source::open(&path) {
            assert!(source.restore(&db, |_, _| {}).await.is_err());
        }
        assert_eq!(db.backup().await.unwrap(), before);
    }
    db.close().await;
}

#[tokio::test]
async fn old_single_record_dpapi_files_are_still_readable() {
    let dir = tempfile::tempdir().unwrap();
    let db = db_in(dir.path()).await;
    let path = dir.path().join("legacy.utbackup");
    let expected = db.backup().await.unwrap();
    let sealed = protection::crypt(&expected, b"uTalk/archive/v1", true).unwrap();
    std::fs::write(&path, sealed.as_slice()).unwrap();
    db.expire_before(i64::MAX).await.unwrap();
    Source::open(&path)
        .unwrap()
        .restore(&db, |_, _| {})
        .await
        .unwrap();
    assert_eq!(expected, db.backup().await.unwrap());
    db.close().await;
}

#[tokio::test]
async fn insufficient_space_never_publishes_a_partial_archive_or_replaces_history() {
    let dir = tempfile::tempdir().unwrap();
    let db = db_in(dir.path()).await;
    let before = db.backup().await.unwrap();
    let count = std::fs::read_dir(dir.path()).unwrap().count();
    let path = dir.path().join("low-space.utbackup");
    let error = stream::save(&db, &path, |_, _| {}, |_| Ok(0))
        .await
        .unwrap_err();
    assert!(error.to_string().contains("磁盘空间不足"));
    assert!(!path.exists());
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), count);
    assert!(space::restore(dir.path(), 1, 1024 * 1024 + 2).is_err());
    assert!(space::restore(dir.path(), 1, u64::MAX).is_ok());
    assert_eq!(before, db.backup().await.unwrap());
    db.close().await;
}
