use super::*;
use crate::{History, Search, schema};
use std::path::Path;

fn key(byte: u8) -> Key {
    Key::new([byte; 32])
}

fn header(path: &Path) -> Vec<u8> {
    let mut head = std::fs::read(path).unwrap();
    head.truncate(16);
    head
}

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("tests/fixtures/history-{name}.sqlite3"))
}

async fn keyed(path: &Path, key: &Key) -> SqliteConnection {
    let options = SqliteConnectOptions::new()
        .filename(path)
        .pragma("key", format!("\"{}\"", key.literal().as_str()));
    SqliteConnection::connect_with(&options).await.unwrap()
}

async fn plain(path: &Path) -> SqliteConnection {
    SqliteConnection::connect_with(&SqliteConnectOptions::new().filename(path))
        .await
        .unwrap()
}

/// [`summary`] without ANALYZE results, which `optimize` on close updates.
async fn content(db: &mut SqliteConnection) -> Summary {
    let mut summary = summary(db, "main").await.unwrap();
    summary
        .rows
        .retain(|table, _| !table.starts_with("sqlite_stat"));
    summary
}

async fn seed(db: &History) {
    sqlx::raw_sql(
        "INSERT INTO conversations(thread,peer_json) VALUES('cipher','{}');
         WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i<500)
         INSERT INTO messages(id,thread,packet,body,sent_at)
         SELECT 100000+i,'cipher',i,'群消息 '||i||' quarterly report',i FROM n;",
    )
    .execute(&db.0)
    .await
    .unwrap();
}

/// Ids of the seeded message numbered `n`, found through the trigram index.
async fn find(db: &History, n: i64) -> Vec<i64> {
    search(db, &format!("群消息 {n} quarterly")).await
}

async fn search(db: &History, query: &str) -> Vec<i64> {
    db.search(Search {
        query: query.into(),
        ..Search::default()
    })
    .await
    .unwrap()
    .into_iter()
    .map(|hit| hit.message.id)
    .collect()
}

/// `History::close` can return while the pool still finishes closing its
/// connections (and their `PRAGMA optimize`) in the background.
async fn settle() {
    tokio::time::sleep(std::time::Duration::from_millis(500)).await;
}

/// Every file in `dir`, with its contents, to prove a refusal changed nothing.
fn snapshot(dir: &Path) -> BTreeMap<OsString, Vec<u8>> {
    std::fs::read_dir(dir)
        .unwrap()
        .map(|entry| {
            let entry = entry.unwrap();
            (entry.file_name(), std::fs::read(entry.path()).unwrap())
        })
        .collect()
}

/// Files in `dir`, without the WAL index and log a closed pool may leave.
/// Those are checked for plaintext by [`assert_sealed`].
fn names(dir: &Path) -> Vec<String> {
    let mut names: Vec<_> = std::fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|name| !name.ends_with("-wal") && !name.ends_with("-shm"))
        .collect();
    names.sort();
    names
}

/// No file in `dir` holds a plaintext page or seeded message text. The WAL
/// index holds no page contents.
fn assert_sealed(dir: &Path) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.to_string_lossy().ends_with("-shm") {
            continue;
        }
        let bytes = std::fs::read(&path).unwrap();
        assert!(
            !bytes.windows(16).any(|w| w == HEADER),
            "{} has a plaintext page",
            path.display()
        );
        assert!(
            !bytes.windows(9).any(|w| w == b"quarterly"),
            "{} has message text",
            path.display()
        );
    }
}

#[test]
fn keys_are_exactly_32_bytes_and_hidden_from_debug() {
    assert!(Key::from_slice(&[1; 31]).is_none());
    assert!(Key::from_slice(&[1; 33]).is_none());
    let key = Key::from_slice(&[0xab; 32]).unwrap();
    assert_eq!(key.literal().as_str(), format!("x'{}'", "ab".repeat(32)));
    assert_eq!(format!("{key:?}"), "Key(..)");
}

#[tokio::test]
async fn formats_are_told_apart_by_the_header() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("h.db");
    assert_eq!(format(&path).unwrap(), Format::Missing);
    std::fs::write(&path, b"").unwrap();
    assert_eq!(format(&path).unwrap(), Format::Missing);
    std::fs::write(sibling(&path, "-wal"), b"log").unwrap();
    assert_eq!(format(&path).unwrap(), Format::Plaintext);
    std::fs::remove_file(sibling(&path, "-wal")).unwrap();
    std::fs::write(&path, b"short").unwrap();
    assert_eq!(format(&path).unwrap(), Format::Encrypted);
    std::fs::remove_file(&path).unwrap();
    History::open(&path).await.unwrap().close().await;
    assert_eq!(format(&path).unwrap(), Format::Plaintext);
    let other = dir.path().join("e.db");
    History::open_encrypted(&other, &key(1))
        .await
        .unwrap()
        .close()
        .await;
    assert_eq!(format(&other).unwrap(), Format::Encrypted);
}

#[tokio::test]
async fn new_databases_are_encrypted_and_reopen_only_with_their_key() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("history.sqlite3");
    let db = History::open_encrypted(&path, &key(7)).await.unwrap();
    seed(&db).await;
    assert_eq!(find(&db, 321).await, vec![100321]);
    db.close().await;
    settle().await;
    assert_ne!(header(&path), HEADER);
    assert_eq!(names(dir.path()), ["history.sqlite3"]);

    settle().await;
    let before = snapshot(dir.path());
    assert!(matches!(
        History::open_encrypted(&path, &key(8)).await.err(),
        Some(Error::Key)
    ));
    assert!(matches!(History::open(&path).await.err(), Some(Error::Key)));
    let after = snapshot(dir.path());
    assert_eq!(after, before, "a refused key changes nothing");

    let db = History::open_encrypted(&path, &key(7)).await.unwrap();
    let fts: bool = sqlx::query_scalar("SELECT sqlite_compileoption_used('ENABLE_FTS5')")
        .fetch_one(&db.0)
        .await
        .unwrap();
    assert!(fts && db.1, "SQLCipher build keeps FTS5");
    assert_eq!(search(&db, "quarterly").await.len(), 50);
    assert_eq!(find(&db, 42).await, vec![100042]);
    let cipher: String = sqlx::query_scalar("PRAGMA cipher_version")
        .fetch_one(&db.0)
        .await
        .unwrap();
    assert!(!cipher.is_empty());
    db.close().await;
    settle().await;
    assert_sealed(dir.path());
}

/// Upgrade a committed release database in plaintext first, as a user of
/// the previous build has it, then convert it.
async fn upgraded_plaintext(dir: &Path, release: &str) -> PathBuf {
    let path = dir.join("history.sqlite3");
    std::fs::copy(fixture(release), &path).unwrap();
    History::open(&path).await.unwrap().close().await;
    settle().await;
    path
}

#[tokio::test]
async fn plaintext_databases_convert_with_every_row_and_drop_plaintext_copies() {
    for release in ["v1.7.0", "v1.8.0"] {
        let dir = tempfile::tempdir().unwrap();
        let path = upgraded_plaintext(dir.path(), release).await;
        let copies: Vec<_> = names(dir.path())
            .into_iter()
            .filter(|n| n.contains(".bak-v"))
            .collect();
        assert!(!copies.is_empty(), "{release}: the upgrade left a backup");
        let db = History::open(&path).await.unwrap();
        seed(&db).await;
        db.close().await;
        settle().await;
        let mut conn = plain(&path).await;
        let expected = content(&mut conn).await;
        conn.close().await.unwrap();

        let db = History::open_encrypted(&path, &key(3)).await.unwrap();
        assert_eq!(find(&db, 77).await, vec![100077]);
        db.close().await;
        settle().await;
        assert_ne!(header(&path), HEADER);
        assert_eq!(names(dir.path()), ["history.sqlite3"], "{release}");
        assert_sealed(dir.path());
        let mut conn = keyed(&path, &key(3)).await;
        let actual = content(&mut conn).await;
        assert_eq!(actual, expected, "{release}");
        assert_eq!(actual.version, schema::LATEST);
        conn.close().await.unwrap();
    }
}

#[tokio::test]
async fn an_old_plaintext_release_converts_before_its_schema_upgrade() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("history.sqlite3");
    std::fs::copy(fixture("v1.7.0"), &path).unwrap();
    let mut conn = plain(&path).await;
    let messages: i64 = sqlx::query_scalar("SELECT count(*) FROM messages")
        .fetch_one(&mut conn)
        .await
        .unwrap();
    conn.close().await.unwrap();
    let db = History::open_encrypted(&path, &key(5)).await.unwrap();
    let after: i64 = sqlx::query_scalar("SELECT count(*) FROM messages")
        .fetch_one(&db.0)
        .await
        .unwrap();
    assert_eq!(after, messages);
    db.close().await;
    settle().await;
    // The schema upgrade ran on the encrypted file, so its backup copy is
    // encrypted too and is kept.
    let copies: Vec<_> = names(dir.path())
        .into_iter()
        .filter(|n| n.contains(".bak-v"))
        .collect();
    assert_eq!(copies.len(), 1);
    let copy = dir.path().join(&copies[0]);
    assert_eq!(format(&copy).unwrap(), Format::Encrypted);
    let mut conn = keyed(&copy, &key(5)).await;
    let check: String = sqlx::query_scalar("PRAGMA integrity_check")
        .fetch_one(&mut conn)
        .await
        .unwrap();
    assert_eq!(check, "ok");
    conn.close().await.unwrap();
}

#[tokio::test]
async fn an_interrupted_conversion_leaves_a_usable_database_at_every_step() {
    for stop in [Stage::Exported, Stage::Verified, Stage::Swapped] {
        let dir = tempfile::tempdir().unwrap();
        let path = upgraded_plaintext(dir.path(), "v1.8.0").await;
        let db = History::open(&path).await.unwrap();
        seed(&db).await;
        db.close().await;
        settle().await;
        let mut conn = plain(&path).await;
        let expected = content(&mut conn).await;
        conn.close().await.unwrap();

        encrypt_until(&path, &key(9), Some(stop)).await.unwrap();
        if stop < Stage::Swapped {
            // Before the swap the original is untouched plaintext.
            assert_eq!(format(&path).unwrap(), Format::Plaintext, "{stop:?}");
            assert!(staging_path(&path).exists());
            let db = History::open(&path).await.unwrap();
            assert_eq!(find(&db, 9).await, vec![100009]);
            db.close().await;
            settle().await;
        } else {
            assert_eq!(format(&path).unwrap(), Format::Encrypted);
            assert!(names(dir.path()).iter().any(|n| n.contains(".bak-v")));
        }

        // The next start finishes the job.
        let db = History::open_encrypted(&path, &key(9)).await.unwrap();
        assert_eq!(find(&db, 9).await, vec![100009], "{stop:?}");
        db.close().await;
        settle().await;
        assert_eq!(names(dir.path()), ["history.sqlite3"], "{stop:?}");
        assert_sealed(dir.path());
        let mut conn = keyed(&path, &key(9)).await;
        assert_eq!(content(&mut conn).await, expected);
        conn.close().await.unwrap();
    }
}

#[tokio::test]
async fn a_truncated_encrypted_copy_is_discarded_and_rebuilt() {
    let dir = tempfile::tempdir().unwrap();
    let path = upgraded_plaintext(dir.path(), "v1.8.0").await;
    encrypt_until(&path, &key(2), Some(Stage::Exported))
        .await
        .unwrap();
    let staging = staging_path(&path);
    let len = std::fs::metadata(&staging).unwrap().len();
    std::fs::OpenOptions::new()
        .write(true)
        .open(&staging)
        .unwrap()
        .set_len(len / 2)
        .unwrap();
    std::fs::write(sibling(&staging, "-journal"), b"partial").unwrap();
    History::open_encrypted(&path, &key(2))
        .await
        .unwrap()
        .close()
        .await;
    assert_eq!(names(dir.path()), ["history.sqlite3"]);
    assert_eq!(format(&path).unwrap(), Format::Encrypted);
}

#[tokio::test]
async fn a_failed_verification_keeps_the_plaintext_original() {
    let dir = tempfile::tempdir().unwrap();
    let path = upgraded_plaintext(dir.path(), "v1.8.0").await;
    let before = std::fs::read(&path).unwrap();
    let staging = staging_path(&path);
    let source = export(&path, &staging, &key(4)).await.unwrap();
    // A copy read back with a different key must fail verification.
    assert!(verify(&staging, &key(6), &source).await.is_err());
    let mut wrong = summary(&mut keyed(&staging, &key(4)).await, "main")
        .await
        .unwrap();
    wrong.rows.insert("messages".into(), -1);
    assert!(matches!(
        verify(&staging, &key(4), &wrong).await,
        Err(Error::Encrypt(_))
    ));
    assert_eq!(std::fs::read(&path).unwrap(), before);
    let db = History::open(&path).await.unwrap();
    db.close().await;
    settle().await;
}

#[tokio::test]
async fn plaintext_copies_next_to_a_new_database_are_kept() {
    let dir = tempfile::tempdir().unwrap();
    let path = upgraded_plaintext(dir.path(), "v1.8.0").await;
    // The user moved the database away but left its upgrade backup.
    std::fs::remove_file(&path).unwrap();
    for suffix in ["-wal", "-shm"] {
        let _ = std::fs::remove_file(sibling(&path, suffix));
    }
    let copies: Vec<_> = names(dir.path());
    assert!(!copies.is_empty() && copies.iter().all(|n| n.contains(".bak-v")));
    let db = History::open_encrypted(&path, &key(1)).await.unwrap();
    db.close().await;
    settle().await;
    assert_eq!(format(&path).unwrap(), Format::Encrypted);
    for copy in copies {
        assert_eq!(format(&dir.path().join(copy)).unwrap(), Format::Plaintext);
    }
}
