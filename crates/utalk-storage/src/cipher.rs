//! SQLCipher encryption at rest. The key is a raw 256-bit value chosen and
//! kept by the caller (the desktop seals it with the OS account); storage
//! never sees how it is protected.
//!
//! An existing plaintext database is converted once, before the pool opens:
//!
//! 1. checkpoint the WAL into the plaintext file;
//! 2. `sqlcipher_export` it into `<file>.encrypting`, keyed;
//! 3. reopen that copy with the key and verify it (cipher and SQLite
//!    integrity checks, `user_version`, row counts of every table);
//! 4. rename it over the original, which replaces it atomically;
//! 5. delete plaintext leftovers: the original's `-wal`/`-shm` and the
//!    `<file>.bak-v<N>` copies older migrations took.
//!
//! A crash before step 4 leaves the plaintext file untouched and the next
//! start repeats the conversion; after it, only cleanup remains, which runs
//! on every encrypted open.
use crate::{Error, Result};
use sqlx::{Connection, SqliteConnection, sqlite::SqliteConnectOptions};
use std::{
    collections::BTreeMap,
    ffi::OsString,
    fmt,
    io::{self, Read},
    path::{Path, PathBuf},
};
use zeroize::Zeroizing;

/// Every plaintext SQLite file starts with this; an SQLCipher file starts
/// with its random salt instead.
const HEADER: &[u8; 16] = b"SQLite format 3\0";

/// A raw SQLCipher key. Wiped from memory when dropped.
pub struct Key(Zeroizing<[u8; 32]>);

impl Key {
    pub const LEN: usize = 32;

    pub fn new(bytes: [u8; 32]) -> Self {
        Self(Zeroizing::new(bytes))
    }

    /// `None` unless `bytes` is exactly [`Key::LEN`] long.
    pub fn from_slice(bytes: &[u8]) -> Option<Self> {
        if bytes.len() != Self::LEN {
            return None;
        }
        let mut key = Zeroizing::new([0; 32]);
        key.copy_from_slice(bytes);
        Some(Self(key))
    }

    pub fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }

    /// SQLCipher's raw key syntax, which skips its passphrase KDF.
    pub(crate) fn literal(&self) -> Zeroizing<String> {
        use std::fmt::Write;
        let mut text = Zeroizing::new(String::with_capacity(3 + 2 * Self::LEN));
        text.push_str("x'");
        for byte in self.0.iter() {
            let _ = write!(text, "{byte:02x}");
        }
        text.push('\'');
        text
    }
}

impl fmt::Debug for Key {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Key(..)")
    }
}

/// What is on disk at a database path, judged from the file header only.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    /// No database yet (or an empty file SQLite would initialise).
    Missing,
    /// A plain SQLite database.
    Plaintext,
    /// Anything else: an SQLCipher database, or a damaged file. Only the key
    /// can tell the two apart, so it is never overwritten.
    Encrypted,
}

pub fn format(path: &Path) -> Result<Format> {
    let mut file = match std::fs::File::open(path) {
        Ok(file) => file,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Format::Missing),
        Err(e) => return Err(Error::File(e)),
    };
    let mut head = Vec::with_capacity(HEADER.len());
    file.by_ref()
        .take(HEADER.len() as u64)
        .read_to_end(&mut head)
        .map_err(Error::File)?;
    Ok(if head.is_empty() {
        // A database created in WAL mode can hold its first pages only in
        // the log until a checkpoint. Such a log is plaintext here.
        if file_len(&sibling(path, "-wal"))? > 0 {
            Format::Plaintext
        } else {
            Format::Missing
        }
    } else if head == HEADER {
        Format::Plaintext
    } else {
        Format::Encrypted
    })
}

fn file_len(path: &Path) -> Result<u64> {
    match std::fs::metadata(path) {
        Ok(meta) => Ok(meta.len()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(0),
        Err(e) => Err(Error::File(e)),
    }
}

/// `<path><suffix>`, next to `path`.
fn sibling(path: &Path, suffix: &str) -> PathBuf {
    let mut name: OsString = path.file_name().unwrap_or_default().to_os_string();
    name.push(suffix);
    path.with_file_name(name)
}

/// Where the encrypted copy is built before it replaces the original.
pub fn staging_path(path: &Path) -> PathBuf {
    sibling(path, ".encrypting")
}

/// The point after which [`encrypt_until`] stops, so tests can leave the
/// files exactly as a crash at that point would.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Stage {
    Exported,
    Verified,
    Swapped,
}

/// Convert the plaintext database at `path` in place. On error the
/// plaintext file is unchanged and still opens without a key.
pub(crate) async fn encrypt(path: &Path, key: &Key) -> Result<()> {
    encrypt_until(path, key, None).await
}

pub(crate) async fn encrypt_until(path: &Path, key: &Key, stop: Option<Stage>) -> Result<()> {
    let staging = staging_path(path);
    discard_staging(path)?;
    let source = export(path, &staging, key).await?;
    if stop == Some(Stage::Exported) {
        return Ok(());
    }
    verify(&staging, key, &source).await?;
    sync(&staging).map_err(Error::File)?;
    if stop == Some(Stage::Verified) {
        return Ok(());
    }
    // A leftover plaintext log next to the encrypted file would be replayed
    // into it. The export checkpointed and closed the last connection, which
    // removes the log; anything still in it was not exported.
    if file_len(&sibling(path, "-wal"))? > 0 {
        return Err(Error::Encrypt("wal".into()));
    }
    for suffix in ["-wal", "-shm"] {
        remove(&sibling(path, suffix))?;
    }
    std::fs::rename(&staging, path).map_err(Error::File)?;
    sync_dir(path);
    if stop == Some(Stage::Swapped) {
        return Ok(());
    }
    discard_plaintext(path)?;
    Ok(())
}

/// Facts about the source that the encrypted copy must reproduce.
#[derive(Debug, PartialEq)]
struct Summary {
    version: i64,
    auto_vacuum: i64,
    rows: BTreeMap<String, i64>,
}

async fn summary(db: &mut SqliteConnection, schema: &str) -> Result<Summary> {
    let version = sqlx::query_scalar(&format!("PRAGMA {schema}.user_version"))
        .fetch_one(&mut *db)
        .await?;
    let auto_vacuum = sqlx::query_scalar(&format!("PRAGMA {schema}.auto_vacuum"))
        .fetch_one(&mut *db)
        .await?;
    // Every table with storage, including FTS shadow tables.
    let tables: Vec<String> = sqlx::query_scalar(&format!(
        "SELECT name FROM {schema}.sqlite_master WHERE type='table' AND rootpage>0"
    ))
    .fetch_all(&mut *db)
    .await?;
    let mut rows = BTreeMap::new();
    for table in tables {
        let count = sqlx::query_scalar(&format!(
            "SELECT count(*) FROM {schema}.\"{}\"",
            table.replace('"', "\"\"")
        ))
        .fetch_one(&mut *db)
        .await?;
        rows.insert(table, count);
    }
    Ok(Summary {
        version,
        auto_vacuum,
        rows,
    })
}

async fn export(path: &Path, staging: &Path, key: &Key) -> Result<Summary> {
    let options = SqliteConnectOptions::new()
        .filename(path)
        .foreign_keys(false);
    let mut db = SqliteConnection::connect_with(&options).await?;
    let result = async {
        let (busy, _, _): (i64, i64, i64) = sqlx::query_as("PRAGMA wal_checkpoint(TRUNCATE)")
            .fetch_one(&mut db)
            .await?;
        if busy != 0 {
            return Err(Error::Encrypt("wal_checkpoint".into()));
        }
        let source = summary(&mut db, "main").await?;
        // The source connection may not create files; ATTACH opens with its
        // flags. SQLite initialises an empty file as a new database.
        std::fs::File::create_new(staging).map_err(Error::File)?;
        let staging = staging.to_str().ok_or(Error::Encrypt("path".into()))?;
        sqlx::query("ATTACH DATABASE ?1 AS encrypted KEY ?2")
            .bind(staging)
            .bind(key.literal().as_str())
            .execute(&mut db)
            .await?;
        // auto_vacuum only applies before the first table exists.
        sqlx::raw_sql(&format!(
            "PRAGMA encrypted.auto_vacuum={}",
            source.auto_vacuum
        ))
        .execute(&mut db)
        .await?;
        sqlx::query("SELECT sqlcipher_export('encrypted')")
            .execute(&mut db)
            .await?;
        sqlx::raw_sql(&format!("PRAGMA encrypted.user_version={}", source.version))
            .execute(&mut db)
            .await?;
        sqlx::query("DETACH DATABASE encrypted")
            .execute(&mut db)
            .await?;
        Ok(source)
    }
    .await;
    // Closing the last connection checkpoints again and deletes the log.
    db.close().await?;
    result
}

async fn verify(staging: &Path, key: &Key, source: &Summary) -> Result<()> {
    let options = SqliteConnectOptions::new()
        .filename(staging)
        .pragma("key", format!("\"{}\"", key.literal().as_str()));
    let mut db = SqliteConnection::connect_with(&options).await?;
    let result = async {
        // Lists pages whose HMAC does not match; none is expected.
        let broken: Vec<String> = sqlx::query_scalar("PRAGMA cipher_integrity_check")
            .fetch_all(&mut db)
            .await?;
        if !broken.is_empty() {
            return Err(Error::Encrypt("cipher_integrity_check".into()));
        }
        let check: String = sqlx::query_scalar("PRAGMA integrity_check")
            .fetch_one(&mut db)
            .await?;
        if check != "ok" {
            return Err(Error::Encrypt("integrity_check".into()));
        }
        if summary(&mut db, "main").await? != *source {
            return Err(Error::Encrypt("row_counts".into()));
        }
        Ok(())
    }
    .await;
    db.close().await?;
    result
}

fn remove(path: &Path) -> Result<()> {
    match std::fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(Error::File(e)),
    }
}

/// Remove an unfinished encrypted copy and its rollback journal.
pub(crate) fn discard_staging(path: &Path) -> Result<()> {
    let staging = staging_path(path);
    for suffix in ["", "-journal", "-wal", "-shm"] {
        remove(&sibling(&staging, suffix))?;
    }
    Ok(())
}

/// Once the database at `path` is encrypted, delete plaintext copies left
/// next to it: upgrade backups taken before encryption, an unfinished
/// encrypted copy and a stale plaintext log. Backups taken after encryption
/// are encrypted and kept. Returns the removed files.
pub(crate) fn discard_plaintext(path: &Path) -> Result<Vec<PathBuf>> {
    discard_staging(path)?;
    let dir = match path.parent() {
        Some(dir) if !dir.as_os_str().is_empty() => dir,
        _ => Path::new("."),
    };
    let prefix = sibling(path, ".bak-v")
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned();
    let mut removed = Vec::new();
    for entry in std::fs::read_dir(dir).map_err(Error::File)? {
        let entry = entry.map_err(Error::File)?;
        let name = entry.file_name();
        if !name.to_string_lossy().starts_with(&prefix) {
            continue;
        }
        let copy = entry.path();
        if format(&copy)? == Format::Plaintext {
            remove(&copy)?;
            removed.push(copy);
        }
    }
    Ok(removed)
}

/// Windows flushes only through a handle opened for writing.
fn sync(path: &Path) -> io::Result<()> {
    std::fs::OpenOptions::new()
        .write(true)
        .open(path)?
        .sync_all()
}

/// Make a rename durable. Windows cannot open a directory this way and
/// commits the rename with the file system journal.
fn sync_dir(path: &Path) {
    #[cfg(unix)]
    if let Some(dir) = path.parent() {
        let dir = if dir.as_os_str().is_empty() {
            Path::new(".")
        } else {
            dir
        };
        let _ = std::fs::File::open(dir).and_then(|d| d.sync_all());
    }
    #[cfg(not(unix))]
    let _ = path;
}

#[cfg(test)]
mod tests;
