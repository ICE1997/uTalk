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

/// T04 measurement, run by hand one phase per process so each reports its own
/// peak memory: UTALK_ARCHIVE_DIR=<dir> UTALK_ARCHIVE_PHASE=fill|backup|restore
/// [UTALK_ARCHIVE_MESSAGES=100000] cargo test -p utalk --release large_history
/// -- --ignored --nocapture. The restore phase follows history_archive: open,
/// space check, safety copy, restore over a history of the same size. It
/// makes its own backup first: the test Keychain stand-in lives one process.
#[cfg(target_os = "macos")]
#[tokio::test]
#[ignore = "writes gigabytes; run by hand"]
async fn large_history_round_trip() {
    use std::time::Instant;
    let dir = std::path::PathBuf::from(std::env::var("UTALK_ARCHIVE_DIR").unwrap());
    let phase = std::env::var("UTALK_ARCHIVE_PHASE").unwrap();
    let key = utalk_storage::Key::new([7; 32]);
    let db = History::open_encrypted(&dir.join("history.sqlite3"), &key)
        .await
        .unwrap();
    let backup = dir.join("big.utbackup");
    let started = Instant::now();
    match phase.as_str() {
        "fill" => {
            let n: u64 =
                std::env::var("UTALK_ARCHIVE_MESSAGES").map_or(100_000, |v| v.parse().unwrap());
            let pool: Vec<char> = "的一是在不了有和人这中大为上个国我以要他时来用们生到作地于出就分对成会可主发年动同工也能下过子说产种面而方后多定行学法所民得经十三之进着等部度家电力里如水化高自二理起小物现实加量都两体制机当使点从业本去把性好应开它合还因由其些然前外天政四日那社义事平形相全表间样与关各重新线内数正心反你明看原又么利比或但质气第向道命此变条只没结解问意建月公无系军很情者最立代想已通并提直题党程展五果料象员革位入常文总次品式活设及管特件长求老头基资边流路级少图山统接知较将组见计别她手角期根论运农指几九区强放决西被干做必战先回则任取据处府"
                .chars()
                .collect();
            let ascii: Vec<char> =
                "abcdefghijklmnopqrstuvwxyz ABCDEFGHIJKLMNOPQRSTUVWXYZ 0123456789 .,"
                    .chars()
                    .collect();
            let pool = if std::env::var("UTALK_ARCHIVE_ASCII").is_ok() {
                ascii
            } else {
                pool
            };
            let mut seed = 0x2545_f491_4f6c_dd1du64;
            let mut journal = utalk_storage::journal::Journal::new(db.clone(), None);
            let peers: Vec<_> = (1..=20)
                .map(|i| Peer::nwt_device(format!("192.0.2.{i}:2425").parse().unwrap()))
                .collect();
            for peer in &peers {
                journal
                    .push(Event::Online { peer: peer.clone() })
                    .await
                    .unwrap();
            }
            for id in 1..=n {
                // Lengths spread from a word to a long paragraph, mean ~300 chars.
                seed ^= seed << 13;
                seed ^= seed >> 7;
                seed ^= seed << 17;
                let len = 4 + (seed % 600) as usize;
                let text: String = (0..len)
                    .map(|i| pool[((seed >> (i % 50)) as usize + i * 31) % pool.len()])
                    .collect();
                journal
                    .push(Event::Incoming {
                        segment: 0,
                        document: None,
                        addr: peers[(id % 20) as usize].addr,
                        id,
                        text,
                    })
                    .await
                    .unwrap();
            }
        }
        "backup" => {
            stream::save(&db, &backup, |_, _| {}, space::available)
                .await
                .unwrap();
        }
        "restore" => {
            // The test stand-in for the Keychain key lives one process, so
            // the backup to restore is made here too.
            stream::save(&db, &backup, |_, _| {}, space::available)
                .await
                .unwrap();
            println!("backup done at {:.1}s", started.elapsed().as_secs_f64());
            let source = stream::Source::open(&backup).unwrap();
            space::restore(&dir, source.bytes(), space::available(&dir).unwrap()).unwrap();
            let guard = dir.join("guard.utbackup");
            stream::save(&db, &guard, |_, _| {}, space::available)
                .await
                .unwrap();
            println!(
                "safety copy done at {:.1}s",
                started.elapsed().as_secs_f64()
            );
            let mut step = 0;
            source
                .restore(&db, |done, total| {
                    if total > 0 && done * 10 / total > step {
                        step = done * 10 / total;
                        println!(
                            "restore {}0% at {:.1}s",
                            step,
                            started.elapsed().as_secs_f64()
                        );
                    }
                })
                .await
                .unwrap();
        }
        // A new installation restoring a large backup: the estimate against
        // the files that actually appear (WAL and database at commit).
        "fresh" => {
            stream::save(&db, &backup, |_, _| {}, space::available)
                .await
                .unwrap();
            let target = dir.join("fresh");
            let _ = std::fs::remove_dir_all(&target);
            std::fs::create_dir(&target).unwrap();
            let fresh = History::open_encrypted(&target.join("history.sqlite3"), &key)
                .await
                .unwrap();
            let source = stream::Source::open(&backup).unwrap();
            let estimate = (0..)
                .step_by(16)
                .find(|mib| space::restore(&target, source.bytes(), mib * 1048576).is_ok())
                .unwrap();
            let peak = std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0));
            let watch = {
                let (peak, target) = (peak.clone(), target.clone());
                std::thread::spawn(move || {
                    while !target.join("done").exists() {
                        let used: u64 = std::fs::read_dir(&target)
                            .unwrap()
                            .filter_map(|e| e.ok()?.metadata().ok())
                            .map(|m| m.len())
                            .sum();
                        peak.fetch_max(used, std::sync::atomic::Ordering::Relaxed);
                        std::thread::sleep(std::time::Duration::from_millis(200));
                    }
                })
            };
            source.restore(&fresh, |_, _| {}).await.unwrap();
            fresh.close().await;
            std::fs::write(target.join("done"), b"").unwrap();
            watch.join().unwrap();
            println!(
                "FRESH estimate {estimate} MiB, peak files {} MiB, final db {:.0} MiB",
                peak.load(std::sync::atomic::Ordering::Relaxed) / 1048576,
                std::fs::metadata(target.join("history.sqlite3"))
                    .unwrap()
                    .len() as f64
                    / 1048576.0
            );
        }
        other => panic!("unknown phase {other}"),
    }
    let elapsed = started.elapsed().as_secs_f64();
    let size =
        |name: &str| std::fs::metadata(dir.join(name)).map_or(0, |m| m.len()) as f64 / 1048576.0;
    let peak = {
        let mut usage = std::mem::MaybeUninit::<libc::rusage>::uninit();
        // SAFETY: getrusage fills the struct for the calling process.
        unsafe { libc::getrusage(libc::RUSAGE_SELF, usage.as_mut_ptr()) };
        unsafe { usage.assume_init() }.ru_maxrss as f64 / 1048576.0 // bytes on macOS
    };
    println!(
        "PHASE {phase}: {elapsed:.1}s, peak RSS {peak:.0} MiB, db {:.0} MiB, wal {:.0} MiB, backup {:.0} MiB",
        size("history.sqlite3"),
        size("history.sqlite3-wal"),
        size("big.utbackup"),
    );
    db.close().await;
}
