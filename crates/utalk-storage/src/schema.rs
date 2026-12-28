//! Versioned schema. `PRAGMA user_version` records the last applied table
//! migration; every database, fresh or upgraded, walks the same ordered list
//! starting from the frozen 1.7/1.8 baseline. Indexes, views and triggers
//! live in objects.sql and are recreated whenever it (or the version)
//! changes, so their definitions always reach existing databases.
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
    // trigger refers to the old name, so the first step drops every object
    // and the last one recreates them, each inside its own transaction.
    let steps: Vec<_> = migrations::pending(version).collect();
    let mut backed_up = fresh;
    for (i, step) in steps.iter().enumerate() {
        if step.rebuild && !backed_up {
            backup(db, path, step.version).await?;
            backed_up = true;
        }
        let objects = Objects {
            drop: i == 0,
            create: (i + 1 == steps.len()).then_some(hash.as_str()),
            fts,
        };
        apply(db, step, objects).await?;
    }
    if steps.is_empty() {
        let mut tx = db.begin_with("BEGIN IMMEDIATE").await?;
        drop_objects(&mut tx).await?;
        create_objects(&mut tx, fts, &hash).await?;
        tx.commit().await?;
    }
    Ok(fts)
}

struct Objects<'a> {
    drop: bool,
    create: Option<&'a str>,
    fts: bool,
}

async fn create_objects(db: &mut SqliteConnection, fts: bool, hash: &str) -> Result<()> {
    sqlx::raw_sql(OBJECTS).execute(&mut *db).await?;
    if fts {
        sqlx::raw_sql(SEARCH).execute(&mut *db).await?;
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
        if objects.drop {
            drop_objects(&mut tx).await?;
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

async fn drop_objects(db: &mut SqliteConnection) -> Result<()> {
    let objects: Vec<(String, String)> = sqlx::query_as(
        "SELECT type,name FROM sqlite_master
         WHERE type IN ('trigger','view') OR (type='index' AND sql IS NOT NULL)
         ORDER BY CASE type WHEN 'trigger' THEN 0 WHEN 'view' THEN 1 ELSE 2 END",
    )
    .fetch_all(&mut *db)
    .await?;
    for (kind, name) in objects {
        let kind = match kind.as_str() {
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
    }
    Ok(())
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
        std::fs::File::open(&target)?.sync_all()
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
