//! SQLite history shared by the Tauri event writer and read commands.
//! IDs on the wire can repeat and need not fit a JS integer. Only local row
//! IDs are used as pagination cursors, read markers and delivery update keys.
use sqlx::{
    SqlitePool,
    sqlite::{
        SqliteAutoVacuum, SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions,
        SqliteSynchronous,
    },
};
#[cfg(test)]
use std::time::SystemTime;
use std::{path::Path, time::Duration};
use thiserror::Error;
use utalk_domain::Peer;

mod append;
mod archive;
mod bootstrap;
mod chat;
pub mod cipher;
mod directory;
mod files;
pub mod group_jobs;
pub mod journal;
pub mod mcp;
mod mcp_peers;
pub mod mcp_sends;
pub mod outbox;
pub mod personal;
mod preferences;
mod promotion;
mod relocation;
pub mod room_text;
mod rooms;
pub mod schema;
mod shake;
mod timeline;

use append::Extra;
pub use archive::{ArchiveBlock, ArchiveManifest, MAX_ARCHIVE, MAX_BLOCK};
pub use chat::{Change, Hit, ReplyRef, SCAN_WINDOW, Search, SearchPage};
pub use cipher::{Format, Key};
pub use directory::DirectoryEntry;
pub use files::{FileFilter, FileStatus};
pub use preferences::Profile;
pub use relocation::{Move, Relocated, Relocation, Verdict, movable};
pub use shake::Shake;
use timeline::{message, native_sent};

pub const PAGE_SIZE: i64 = 50;

fn new_id() -> String {
    uuid::Uuid::new_v4().simple().to_string()
}

#[cfg(test)]
fn snapshot(
    path: std::path::PathBuf,
    size: u64,
    items: Option<usize>,
) -> utalk_domain::FileSnapshot {
    utalk_domain::FileSnapshot {
        path,
        size,
        items,
        modified: SystemTime::UNIX_EPOCH,
        digest: [0xA5; 32],
    }
}

#[derive(Debug, Error)]
pub enum Error {
    #[error("传输设置超出范围")]
    InvalidLimits,
    #[error("分类限 1–24 字，常用语限 1–1000 字，最多保存 200 条")]
    InvalidPhrase,
    #[error("请选择未来的提醒时间")]
    InvalidReminder,
    #[error("备份版本不受支持或内容已损坏")]
    Archive,
    #[error("这份备份来自其他设备或其他安装，只能恢复到还没有聊天记录的新安装中")]
    ArchiveOtherInstall,
    #[error("旧格式备份数据超过 128 MiB")]
    ArchiveSize,
    #[error("单条备份记录超过 8 MiB")]
    ArchiveRow,
    #[error("读写备份失败，{0}")]
    ArchiveIo(std::io::Error),
    #[error("聊天记录由更新版本的 uTalk 创建（数据库版本 {0}），请安装新版后再打开")]
    SchemaTooNew(i64),
    #[error("聊天记录升级失败（版本 {0}：{1}），原数据未改动")]
    Migration(i64, String),
    #[error("升级前无法备份聊天记录，{0}")]
    Backup(std::io::Error),
    #[error("聊天记录无法用本机保存的密钥解密：密钥不匹配，或数据库文件已损坏。文件未改动")]
    Key,
    #[error("聊天记录加密失败（{0}），原数据未改动")]
    Encrypt(String),
    #[error("无法读写聊天记录文件，{0}")]
    File(std::io::Error),
    #[error("历史数据库错误：{0}")]
    Database(#[from] sqlx::Error),
    #[error("无法读写联系人信息：{0}")]
    Metadata(#[from] serde_json::Error),
    #[error("收到未知会话的消息")]
    NoPeer,
    #[error("备注和分组最多各 32 个字符，不能含控制字符")]
    InvalidProfile,
    #[error("地址、设备标识或原会话已变化，请重新核对两端名片")]
    Relocation,
    #[error("内网通通讯录中的设备信息无效")]
    InvalidDirectoryEntry,
    #[error("待发送消息过长、队列已满或设备标识无效")]
    InvalidPending,
    #[error("还有待发消息或附件，先在对应会话中处理或等待完成")]
    PendingTexts,
    #[error("还有待发群附件，先在成员回执中取消补发或等待完成")]
    PendingGroup,
    #[error("消息不存在或已删除")]
    Missing,
    #[error("请先处理待确认消息和未结束的文件传输")]
    Active,
}
type Result<T> = std::result::Result<T, Error>;

pub use utalk_domain::{Message, Page, Thread, TransferRecord};

#[derive(Clone)]
pub struct History(SqlitePool, bool);

/// The single place every connection is configured. sqlx always sends
/// SQLCipher's `PRAGMA key` first, so no pooled connection can run unkeyed.
fn connect_options(path: &Path, key: Option<&Key>) -> SqliteConnectOptions {
    let options = SqliteConnectOptions::new()
        .filename(path)
        .create_if_missing(true)
        .foreign_keys(true)
        .journal_mode(SqliteJournalMode::Wal)
        // Outbox claims rely on a committed claim surviving power loss.
        .synchronous(SqliteSynchronous::Full)
        .busy_timeout(Duration::from_secs(5))
        // Truncate the WAL after a checkpoint instead of keeping its peak size.
        .pragma("journal_size_limit", (64 * 1024 * 1024).to_string())
        .optimize_on_close(true, 400);
    match key {
        Some(key) => options.pragma("key", format!("\"{}\"", key.literal().as_str())),
        None => options,
    }
}

/// A wrong key surfaces as SQLITE_NOTADB on the first statement.
fn keyed(error: sqlx::Error) -> Error {
    match error.as_database_error().and_then(|e| e.code()) {
        Some(code) if code == "26" => Error::Key,
        _ => Error::Database(error),
    }
}

impl History {
    /// Open an unencrypted database. Tests and tools use this; the desktop
    /// opens its history with [`History::open_encrypted`].
    pub async fn open(path: &Path) -> Result<Self> {
        Self::connect(path, None).await
    }

    /// Open the SQLCipher database at `path`, creating it when missing and
    /// converting it first when it is still plaintext (see [`cipher`]). The
    /// caller must have stored `key` durably before calling this. A wrong
    /// key is refused with [`Error::Key`] without changing any file.
    pub async fn open_encrypted(path: &Path, key: &Key) -> Result<Self> {
        let format = cipher::format(path)?;
        match format {
            Format::Plaintext => cipher::encrypt(path, key).await?,
            Format::Missing | Format::Encrypted => cipher::discard_staging(path)?,
        }
        let history = Self::connect(path, Some(key)).await?;
        // Plaintext upgrade copies go once their data is in the encrypted
        // file (converted now, or before an interrupted cleanup). Next to a
        // new, empty database they may be the only copy left, so they stay.
        if format != Format::Missing {
            for copy in cipher::discard_plaintext(path)? {
                eprintln!("已删除加密前的明文备份：{}", copy.display());
            }
        }
        Ok(history)
    }

    async fn connect(path: &Path, key: Option<&Key>) -> Result<Self> {
        if !path.try_exists().map_err(Error::Backup)? {
            // auto_vacuum only sticks when set before WAL mode on an empty
            // file (sqlx sends it first). It is no pool option: on an existing
            // file the pragma waits for writers. schema::compact converts
            // older files.
            let options = connect_options(path, key).auto_vacuum(SqliteAutoVacuum::Incremental);
            use sqlx::Connection;
            sqlx::SqliteConnection::connect_with(&options)
                .await?
                .close()
                .await?;
        }
        let db = SqlitePoolOptions::new()
            .max_connections(3)
            .connect_with(connect_options(path, key))
            .await
            .map_err(keyed)?;
        let mut conn = db.acquire().await?;
        let fts = schema::migrate(&mut conn, path).await?;
        schema::compact(&mut conn, path).await?;
        let mut tx = sqlx::Connection::begin(&mut *conn).await?;
        bootstrap::recover(&mut tx).await?;
        tx.commit().await?;
        drop(conn);
        Ok(Self(db, fts))
    }

    /// Close every connection and leave no WAL behind, so the database file
    /// alone holds the history once this returns.
    ///
    /// sqlx 0.8's `Pool::close` can miss a connection whose return to the
    /// idle queue races with it; that one would stay open until the pool is
    /// dropped, so close again until none is left. And when two connections
    /// close at once, each sees the other and neither checkpoints: one lone
    /// connection opened and closed afterwards does.
    pub async fn close(&self) {
        for _ in 0..1000 {
            self.0.close().await;
            if self.0.size() == 0 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        let options = self.0.connect_options();
        let mut wal = options.get_filename().as_os_str().to_owned();
        wal.push("-wal");
        if Path::new(&wal).exists() {
            use sqlx::Connection;
            let last = sqlx::SqliteConnection::connect_with(&options).await;
            if let Ok(last) = last {
                let _ = last.close().await;
            }
        }
    }
}
