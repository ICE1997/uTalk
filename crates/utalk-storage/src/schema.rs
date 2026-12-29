//! Versioned schema. `PRAGMA user_version` records the last applied table
//! migration; every database, fresh or upgraded, walks the same ordered list
//! starting from the frozen 1.7/1.8 baseline. Indexes, views and triggers
//! live in objects.sql. Whenever it (or the version) changes, objects whose
//! definition differs are dropped and missing ones created, so edits always
//! reach existing databases while untouched indexes are not rebuilt.
use crate::{Error, Result, directory, promotion};
use sqlx::{Connection, SqliteConnection};
use std::path::{Path, PathBuf};

mod migrations;

const OBJECTS: &str = include_str!("schema/objects.sql");
const SEARCH: &str = include_str!("schema/search.sql");

/// The newest table layout this build understands.
pub const LATEST: i64 = migrations::LATEST;

/// Run on a dedicated connection before the pool is used by anyone else.
/// Returns whether this SQLite build supports full text indexing.
pub(crate) async fn migrate(db: &mut SqliteConnection, path: &Path) -> Result<bool> {
    let version: i64 = sqlx::query_scalar("PRAGMA user_version")
        .fetch_one(&mut *db)
        .await?;
    if version > LATEST {
        return Err(Error::SchemaTooNew(version));
    }
    let fts: bool = sqlx::query_scalar("SELECT sqlite_compileoption_used('ENABLE_FTS5')")
        .fetch_one(&mut *db)
        .await?;
    let hash = objects_hash(fts);
    if version == LATEST && stored_hash(db).await?.as_deref() == Some(hash.as_str()) {
        return Ok(fts);
    }
    let fresh = version == 0
        && !sqlx::query_scalar::<_, bool>(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table')",
        )
        .fetch_one(&mut *db)
        .await?;
    // Table rebuilds rename tables, which SQLite refuses while a view or
    // trigger refers to the old name, and data migrations must not fire
    // triggers. So the first step drops every trigger and view (and, before
    // a rebuild, every index) and the last one reconciles them, each inside
    // its own transaction. Indexes are what take long on a big history.
    let steps: Vec<_> = migrations::pending(version).collect();
    let indexes = steps.iter().any(|step| step.rebuild);
    let mut backed_up = fresh;
    for (i, step) in steps.iter().enumerate() {
        if step.rebuild && !backed_up {
            backup(db, path, step.version).await?;
            backed_up = true;
        }
        let objects = Objects {
            drop: (i == 0).then_some(indexes),
            create: (i + 1 == steps.len()).then_some(hash.as_str()),
            fts,
        };
        apply(db, step, objects).await?;
    }
    if steps.is_empty() {
        let mut tx = db.begin_with("BEGIN IMMEDIATE").await?;
        create_objects(&mut tx, fts, &hash).await?;
        tx.commit().await?;
    }
    Ok(fts)
}

struct Objects<'a> {
    /// Drop objects before the step; `true` includes indexes.
    drop: Option<bool>,
    create: Option<&'a str>,
    fts: bool,
}

/// Bring indexes, views and triggers in line with objects.sql (and
/// search.sql): drop what differs or is gone from the files, then create
/// what is missing in file order. Unchanged objects are left alone.
async fn create_objects(db: &mut SqliteConnection, fts: bool, hash: &str) -> Result<()> {
    let wanted: Vec<Object> = statements(OBJECTS)
        .chain(statements(if fts { SEARCH } else { "" }))
        .collect();
    let existing = existing_objects(db).await?;
    for (kind, name, sql) in &existing {
        let same = wanted
            .iter()
            .any(|o| o.name == *name && o.kind == kind.as_str() && o.sql == normalize(sql));
        if !same {
            drop_object(db, kind, name).await?;
        }
    }
    // Dropping a view also drops its INSTEAD OF triggers: ask again.
    let existing = existing_objects(db).await?;
    for object in &wanted {
        if !existing.iter().any(|(_, name, _)| *name == object.name) {
            sqlx::raw_sql(object.text).execute(&mut *db).await?;
        }
    }
    sqlx::query(
        "INSERT INTO schema_meta(key,value) VALUES('objects',?)
         ON CONFLICT(key) DO UPDATE SET value=excluded.value",
    )
    .bind(hash)
    .execute(&mut *db)
    .await?;
    Ok(())
}

/// One migration, its version bump and (for rebuilds) the foreign key check
/// commit together. Rebuilds follow SQLite's 12-step procedure, which needs
/// foreign key enforcement switched off outside the transaction.
async fn apply(
    db: &mut SqliteConnection,
    step: &migrations::Step,
    objects: Objects<'_>,
) -> Result<()> {
    if step.rebuild {
        sqlx::query("PRAGMA foreign_keys=OFF")
            .execute(&mut *db)
            .await?;
    }
    let result = async {
        let mut tx = db.begin_with("BEGIN IMMEDIATE").await?;
        if let Some(indexes) = objects.drop {
            drop_objects(&mut tx, indexes).await?;
        }
        migrations::run(&mut tx, step, objects.fts).await?;
        if step.rebuild {
            let broken: Option<String> =
                sqlx::query_scalar("SELECT \"table\" FROM pragma_foreign_key_check LIMIT 1")
                    .fetch_optional(&mut *tx)
                    .await?;
            if let Some(table) = broken {
                return Err(Error::Migration(step.version, table));
            }
        }
        if let Some(hash) = objects.create {
            create_objects(&mut tx, objects.fts, hash).await?;
        }
        sqlx::raw_sql(&format!("PRAGMA user_version={}", step.version))
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(())
    }
    .await;
    if step.rebuild {
        sqlx::query("PRAGMA foreign_keys=ON")
            .execute(&mut *db)
            .await?;
    }
    result
}

async fn drop_objects(db: &mut SqliteConnection, indexes: bool) -> Result<()> {
    for (kind, name, _) in existing_objects(db).await? {
        if indexes || kind != "index" {
            drop_object(db, &kind, &name).await?;
        }
    }
    Ok(())
}

/// Every trigger, view and explicit index, triggers first.
async fn existing_objects(db: &mut SqliteConnection) -> Result<Vec<(String, String, String)>> {
    Ok(sqlx::query_as(
        "SELECT type,name,sql FROM sqlite_master
         WHERE type IN ('trigger','view') OR (type='index' AND sql IS NOT NULL)
         ORDER BY CASE type WHEN 'trigger' THEN 0 WHEN 'view' THEN 1 ELSE 2 END",
    )
    .fetch_all(&mut *db)
    .await?)
}

async fn drop_object(db: &mut SqliteConnection, kind: &str, name: &str) -> Result<()> {
    let kind = match kind {
        "trigger" => "TRIGGER",
        "view" => "VIEW",
        _ => "INDEX",
    };
    sqlx::raw_sql(&format!(
        "DROP {kind} IF EXISTS \"{}\"",
        name.replace('"', "\"\"")
    ))
    .execute(&mut *db)
    .await?;
    Ok(())
}

/// One CREATE statement of objects.sql or search.sql.
struct Object<'a> {
    kind: &'static str,
    name: &'a str,
    /// As executed, without the semicolon.
    text: &'a str,
    /// Whitespace collapsed, for comparing with sqlite_master.sql.
    sql: String,
}

/// Split an objects file into its CREATE statements. Lines starting with
/// `--` between statements are comments. A statement ends with a line ending
/// in `;`, except a trigger, which ends with `END;`.
fn statements(file: &str) -> impl Iterator<Item = Object<'_>> {
    let mut rest = file;
    std::iter::from_fn(move || {
        loop {
            let line_end = rest.find('\n').map_or(rest.len(), |i| i + 1);
            let line = rest[..line_end].trim();
            if line.is_empty() || line.starts_with("--") {
                if line_end == 0 || rest.is_empty() {
                    return None;
                }
                rest = &rest[line_end..];
                continue;
            }
            break;
        }
        let start = rest;
        let mut words = start.split_whitespace();
        let (create, kind) = (words.next(), words.next());
        assert_eq!(
            create,
            Some("CREATE"),
            "objects.sql: {}",
            &start[..40.min(start.len())]
        );
        let kind = match kind {
            Some("INDEX") => "index",
            Some("VIEW") => "view",
            Some("TRIGGER") => "trigger",
            other => panic!("objects.sql: CREATE {other:?}"),
        };
        let name = words.next().expect("objects.sql: unnamed object");
        let mut end = 0;
        loop {
            let line_end = start[end..].find('\n').map_or(start.len(), |i| end + i + 1);
            let line = start[end..line_end].trim();
            let last = if kind == "trigger" {
                line == "END;"
            } else {
                !line.starts_with("--") && line.ends_with(';')
            };
            if last || line_end == start.len() {
                let semicolon = start[..line_end]
                    .rfind(';')
                    .expect("objects.sql: no semicolon");
                let text = &start[..semicolon];
                rest = &start[line_end..];
                return Some(Object {
                    kind,
                    name,
                    text,
                    sql: normalize(text),
                });
            }
            end = line_end;
        }
    })
}

fn normalize(sql: &str) -> String {
    sql.split_whitespace().collect::<Vec<_>>().join(" ")
}

async fn stored_hash(db: &mut SqliteConnection) -> Result<Option<String>> {
    if !sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='schema_meta')",
    )
    .fetch_one(&mut *db)
    .await?
    {
        return Ok(None);
    }
    Ok(
        sqlx::query_scalar("SELECT value FROM schema_meta WHERE key='objects'")
            .fetch_optional(&mut *db)
            .await?,
    )
}

/// FNV-1a is enough to notice an edited objects.sql; it is not a security check.
fn objects_hash(fts: bool) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    let search = if fts { SEARCH } else { "" };
    for byte in OBJECTS.bytes().chain([0]).chain(search.bytes()) {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    format!("{hash:016x}")
}

/// Location of the copy taken before the first table rebuild of an upgrade.
pub fn backup_path(path: &Path, version: i64) -> PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(format!(".bak-v{version}"));
    path.with_file_name(name)
}

/// Copy the database file after moving every WAL frame into it. Nothing else
/// has the pool yet, so the checkpoint cannot be blocked by readers.
async fn backup(db: &mut SqliteConnection, path: &Path, version: i64) -> Result<()> {
    let (busy, _, _): (i64, i64, i64) = sqlx::query_as("PRAGMA wal_checkpoint(TRUNCATE)")
        .fetch_one(&mut *db)
        .await?;
    if busy != 0 {
        return Err(Error::Migration(version, "wal_checkpoint".into()));
    }
    let target = backup_path(path, version);
    let copy = || -> std::io::Result<()> {
        std::fs::copy(path, &target)?;
        // Windows only flushes a handle opened for writing (else error 5).
        std::fs::OpenOptions::new()
            .write(true)
            .open(&target)?
            .sync_all()
    };
    copy().map_err(Error::Backup)
}

/// Version 1. Bring a 1.7.x/1.8.0 database (or an empty file) to the frozen
/// baseline exactly like the old idempotent bootstrap did, once.
async fn baseline(db: &mut SqliteConnection, fts: bool) -> Result<()> {
    let existing_directory: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='nwt_contacts')",
    )
    .fetch_one(&mut *db)
    .await?;
    let existing_promotions: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='nwt_promotion')",
    )
    .fetch_one(&mut *db)
    .await?;
    let existing_outbox: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='outbox')",
    )
    .fetch_one(&mut *db)
    .await?;
    // Databases from before outbox deadlines lack the column. Add it before
    // the baseline's IF NOT EXISTS skips the table.
    if existing_outbox
        && !sqlx::query_scalar::<_, bool>(
            "SELECT EXISTS(SELECT 1 FROM pragma_table_info('outbox') WHERE name='expires')",
        )
        .fetch_one(&mut *db)
        .await?
    {
        sqlx::query("ALTER TABLE outbox ADD COLUMN expires INTEGER")
            .execute(&mut *db)
            .await?;
    }
    sqlx::raw_sql(include_str!("schema/baseline.sql"))
        .execute(&mut *db)
        .await?;
    if !existing_promotions {
        promotion::rebuild(db).await?;
    }
    if !existing_directory {
        directory::from_old_chats(db).await?;
    }
    if fts
        && !sqlx::query_scalar::<_, bool>(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE name='message_fts')",
        )
        .fetch_one(&mut *db)
        .await?
    {
        sqlx::raw_sql(
            "CREATE VIRTUAL TABLE message_fts USING fts5(body,content='messages',content_rowid='id',tokenize='trigram');
             INSERT INTO message_fts(message_fts) VALUES('rebuild');",
        )
        .execute(&mut *db)
        .await?;
    }
    sqlx::query("INSERT OR IGNORE INTO installation VALUES(1,?)")
        .bind(crate::new_id())
        .execute(&mut *db)
        .await?;
    Ok(())
}

/// Switch a database created before version 7 to incremental auto-vacuum.
/// This needs a one-time VACUUM, which rewrites the whole file outside any
/// transaction; it is skipped (and retried at the next start) when the disk
/// cannot hold a second copy plus its WAL.
pub(crate) async fn compact(db: &mut SqliteConnection, path: &Path) -> Result<()> {
    let mode: i64 = sqlx::query_scalar("PRAGMA auto_vacuum")
        .fetch_one(&mut *db)
        .await?;
    if mode == 2 {
        return Ok(());
    }
    // SQLCipher answers page_size as text on a keyed connection.
    let (pages, size): (i64, i64) = sqlx::query_as(
        "SELECT page_count,CAST(page_size AS INTEGER) FROM pragma_page_count, pragma_page_size",
    )
    .fetch_one(&mut *db)
    .await?;
    let bytes = u64::try_from(pages.saturating_mul(size)).unwrap_or(u64::MAX);
    let needed = bytes.saturating_mul(2).saturating_add(64 * 1024 * 1024);
    let dir = path.parent().unwrap_or(Path::new("."));
    match space::available(dir) {
        Ok(free) if free >= needed => {}
        Ok(free) => {
            eprintln!("磁盘可用空间不足（{free} 字节，需要 {needed} 字节），暂不整理聊天记录文件");
            return Ok(());
        }
        Err(e) => {
            eprintln!("无法检查磁盘空间，暂不整理聊天记录文件：{e}");
            return Ok(());
        }
    }
    sqlx::raw_sql("PRAGMA auto_vacuum=INCREMENTAL; VACUUM;")
        .execute(&mut *db)
        .await?;
    Ok(())
}

/// Return free pages to the file system in bounded steps, so a writer never
/// waits long behind a large cleanup.
pub(crate) async fn reclaim(pool: &sqlx::SqlitePool) -> Result<()> {
    loop {
        let free: i64 = sqlx::query_scalar("PRAGMA freelist_count")
            .fetch_one(pool)
            .await?;
        if free == 0 {
            return Ok(());
        }
        sqlx::raw_sql("PRAGMA incremental_vacuum(2048)")
            .execute(pool)
            .await?;
        let after: i64 = sqlx::query_scalar("PRAGMA freelist_count")
            .fetch_one(pool)
            .await?;
        // Not in incremental mode (a skipped conversion): nothing to do.
        if after >= free {
            return Ok(());
        }
    }
}

mod space {
    use std::{io, path::Path};

    #[cfg(unix)]
    pub(super) fn available(dir: &Path) -> io::Result<u64> {
        use std::{ffi::CString, os::unix::ffi::OsStrExt};
        let path = CString::new(dir.as_os_str().as_bytes()).map_err(io::Error::other)?;
        let mut stat = std::mem::MaybeUninit::<libc::statvfs>::uninit();
        // SAFETY: `path` is NUL-terminated and `stat` is written on success.
        if unsafe { libc::statvfs(path.as_ptr(), stat.as_mut_ptr()) } != 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: statvfs returned 0, so the struct is initialised.
        let stat = unsafe { stat.assume_init() };
        #[allow(clippy::unnecessary_cast)]
        Ok((stat.f_bavail as u64).saturating_mul(stat.f_frsize as u64))
    }

    #[cfg(windows)]
    pub(super) fn available(dir: &Path) -> io::Result<u64> {
        use std::{os::windows::ffi::OsStrExt, ptr::null_mut};
        use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
        let path: Vec<u16> = dir.as_os_str().encode_wide().chain(Some(0)).collect();
        let mut free = 0;
        // SAFETY: `path` is NUL-terminated; the other outputs are optional.
        if unsafe { GetDiskFreeSpaceExW(path.as_ptr(), &mut free, null_mut(), null_mut()) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(free)
    }

    #[cfg(not(any(unix, windows)))]
    pub(super) fn available(_: &Path) -> io::Result<u64> {
        Err(io::Error::other("unsupported platform"))
    }
}
