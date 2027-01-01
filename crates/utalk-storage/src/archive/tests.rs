use super::*;

async fn sample() -> Result<(tempfile::TempDir, History)> {
    let tmp = tempfile::tempdir().unwrap();
    let db = History::open(&tmp.path().join("archive.db")).await?;
    sqlx::raw_sql(
        "INSERT INTO conversations(thread,peer_json) VALUES('a','{}');
         INSERT INTO messages(id,thread,packet,body,sent_at) VALUES
             (1,'a','1','past',1),(2,'a','2','future',2),(3,'a','3','done',3);
         INSERT INTO bookmarks VALUES(1);
         INSERT INTO message_marks(id,pinned,due,notified) VALUES
             (1,1,1,0),(2,0,4102444800000,0),(3,0,1,1);
         INSERT INTO message_actions(id,title,due) VALUES
             (1,'past task',1),(2,'future task',4102444800000),(3,'no due date',NULL);
         INSERT INTO relocations VALUES('a','192.0.2.1','192.0.2.2',5);
         INSERT INTO shakes VALUES('a',1,6);",
    )
    .execute(&db.0)
    .await?;
    Ok((tmp, db))
}

#[tokio::test]
async fn restores_marks_and_tasks_without_replaying_overdue_notifications() -> Result<()> {
    let (tmp, db) = sample().await?;
    let data = db.backup().await?;
    db.save_phrase(None, "local", "added after backup").await?;
    sqlx::query("DELETE FROM messages").execute(&db.0).await?;
    assert!(db.marks().await?.is_empty());
    db.restore(&data).await?;
    db.close().await;
    let db = History::open(&tmp.path().join("archive.db")).await?;
    // Address changes and 振屏 lines come back with their conversation.
    for (table, rows) in [("relocations", 1), ("shakes", 1)] {
        let n: i64 = sqlx::query_scalar(&format!("SELECT count(*) FROM {table}"))
            .fetch_one(&db.0)
            .await?;
        assert_eq!(n, rows, "{table}");
    }
    let marks = db.marks().await?;
    assert_eq!(marks.len(), 6);
    assert!(marks.iter().any(|m| m.pinned && m.id == 1 && m.notified));
    assert!(
        marks
            .iter()
            .any(|m| m.action.as_deref() == Some("past task") && m.notified)
    );
    assert!(
        marks
            .iter()
            .any(|m| m.id == 3 && m.action.is_some() && m.due.is_none() && !m.notified)
    );
    assert_eq!(marks.iter().filter(|m| m.notified).count(), 3);
    // Settings are part of the archive since version 4.
    assert!(
        !db.phrases()
            .await?
            .iter()
            .any(|p| p.body == "added after backup")
    );
    assert!(!db.take_due(4102444799999).await?);
    assert!(db.take_due(4102444800000).await?);
    assert!(!db.take_due(4102444800000).await?);
    assert_eq!(db.marks().await?.iter().filter(|m| m.notified).count(), 5);
    Ok(())
}

#[tokio::test]
async fn legacy_archives_do_not_inherit_marks_and_the_safety_copy_restores_them() -> Result<()> {
    let (_tmp, db) = sample().await?;
    let safety = db.backup().await?;
    for (version, tables) in [(1, 10), (2, 11), (3, HISTORY)] {
        let mut legacy: Archive = serde_json::from_slice(&safety)?;
        legacy.version = version;
        legacy.rows.truncate(tables);
        db.save_phrase(None, "local", "kept by an old archive")
            .await?;
        db.restore(&serde_json::to_vec(&legacy)?).await?;
        assert_eq!(db.marks().await?.is_empty(), version < 3);
        // An archive without the settings tables leaves them alone.
        assert!(
            db.phrases()
                .await?
                .iter()
                .any(|p| p.body == "kept by an old archive")
        );
        let id: i64 = sqlx::query_scalar("SELECT id FROM bookmarks")
            .fetch_one(&db.0)
            .await?;
        assert_eq!(id, 1);
        db.restore(&safety).await?;
        assert_eq!(db.marks().await?.len(), 6);
    }
    Ok(())
}

#[tokio::test]
async fn invalid_last_table_rolls_back_the_whole_restore() -> Result<()> {
    let (_tmp, db) = sample().await?;
    let mut broken: Archive = serde_json::from_slice(&db.backup().await?)?;
    broken.rows[HISTORY - 1] = r#"[[999,"missing message",null,0]]"#.into();
    sqlx::query("UPDATE messages SET body='newer' WHERE id=1")
        .execute(&db.0)
        .await?;
    let before = db.backup().await?;
    assert!(db.restore(&serde_json::to_vec(&broken)?).await.is_err());
    assert_eq!(before, db.backup().await?);
    Ok(())
}

#[tokio::test]
async fn batched_restore_is_atomic_across_sparse_tables_and_read_faults() -> Result<()> {
    let (_tmp, db) = sample().await?;
    sqlx::query(
        "WITH RECURSIVE series(n) AS (VALUES(1) UNION ALL SELECT n+1 FROM series WHERE n<4097)
         INSERT INTO contact_profiles(thread,data)
         SELECT printf('%d',n*2),json_object('alias',printf('%0500d',n)) FROM series",
    )
    .execute(&db.0)
    .await?;
    sqlx::query("DELETE FROM contact_profiles WHERE rowid=12")
        .execute(&db.0)
        .await?;
    let mut header = None;
    let mut batches = Vec::new();
    db.backup_blocks(|block| {
        match block {
            ArchiveBlock::Manifest(h) => header = Some(h.clone()),
            ArchiveBlock::Rows { json, .. } => batches.push(json.to_owned()),
        }
        Ok(())
    })
    .await?;
    let header = header.unwrap();
    assert_eq!(header.blocks[3], 4);
    assert_eq!(header.block_count(), batches.len() as u64);
    let old = db.backup().await?;
    db.restore(&old).await?;
    sqlx::query("DELETE FROM contact_profiles")
        .execute(&db.0)
        .await?;
    let before = db.backup().await?;
    let mut iter = batches[..batches.len() - 1].iter();
    assert!(
        db.restore_blocks(&header, || iter.next().ok_or(Error::Archive))
            .await
            .is_err()
    );
    assert_eq!(before, db.backup().await?);
    let mut iter = batches.iter();
    db.restore_blocks(&header, || iter.next().ok_or(Error::Archive))
        .await?;
    let rows: i64 = sqlx::query_scalar("SELECT count(*) FROM contact_profiles")
        .fetch_one(&db.0)
        .await?;
    assert_eq!(rows, 4096);
    assert_eq!(db.marks().await?.len(), 6);
    Ok(())
}

#[tokio::test]
async fn oversized_single_row_is_rejected_before_output() -> Result<()> {
    let (_tmp, db) = sample().await?;
    sqlx::query("INSERT INTO contact_profiles(thread,data) VALUES('a',printf('%0*d',?,0))")
        .bind(MAX_BLOCK as i64)
        .execute(&db.0)
        .await?;
    assert!(matches!(
        db.backup_blocks(|_| panic!("oversized snapshot")).await,
        Err(Error::ArchiveRow)
    ));
    Ok(())
}

#[tokio::test]
#[ignore = "large archive round trip uses over 500 MiB of temporary disk space"]
async fn stream_roundtrip_exceeds_the_legacy_archive_limit() -> Result<()> {
    use std::io::{Read, Seek, Write};
    let (_tmp, db) = sample().await?;
    sqlx::query(
        "WITH RECURSIVE series(n) AS (VALUES(1) UNION ALL SELECT n+1 FROM series WHERE n<33000)
         INSERT INTO contact_profiles(thread,data)
         SELECT printf('%d',n),json_object('alias',printf('%04096d',n)) FROM series",
    )
    .execute(&db.0)
    .await?;
    assert!(matches!(db.backup().await, Err(Error::ArchiveSize)));
    let mut stream = tempfile::tempfile().unwrap();
    let mut header = None;
    let mut peak = 0;
    let start = std::time::Instant::now();
    db.backup_blocks(|block| {
        match block {
            ArchiveBlock::Manifest(h) => header = Some(h.clone()),
            ArchiveBlock::Rows { json, .. } => {
                peak = peak.max(json.len());
                stream
                    .write_all(&(json.len() as u32).to_le_bytes())
                    .unwrap();
                stream.write_all(json.as_bytes()).unwrap();
            }
        }
        Ok(())
    })
    .await?;
    let header = header.unwrap();
    assert!(header.bytes() > MAX_ARCHIVE as u64);
    assert!(peak <= 1024 * 1024);
    let export = start.elapsed();
    stream.rewind().unwrap();
    let start = std::time::Instant::now();
    db.restore_blocks(&header, || {
        let mut size = [0; 4];
        stream.read_exact(&mut size).unwrap();
        let mut payload = vec![0; u32::from_le_bytes(size) as usize];
        stream.read_exact(&mut payload).unwrap();
        Ok(payload)
    })
    .await?;
    let restore = start.elapsed();
    eprintln!(
        "streamed {} bytes, {} blocks, largest {peak} bytes, export {export:?}, restore {restore:?}",
        header.bytes(),
        header.block_count()
    );
    let rows: i64 = sqlx::query_scalar("SELECT count(*) FROM contact_profiles WHERE cast(json_extract(data,'$.alias') AS INTEGER)=cast(thread AS INTEGER)").fetch_one(&db.0).await?;
    assert_eq!(rows, 33000);
    Ok(())
}

#[tokio::test]
async fn expiry_keeps_originals_of_queued_forwards_and_quotes() -> Result<()> {
    let tmp = tempfile::tempdir().unwrap();
    let db = History::open(&tmp.path().join("expire.db")).await?;
    sqlx::raw_sql(
        "INSERT INTO conversations(thread,peer_json) VALUES('a','{}');
         WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i<5)
         INSERT INTO messages(id,thread,packet,body,sent_at) SELECT i,'a',i,'old',i FROM n;
         INSERT INTO outbox(id,thread,identity,body,state) VALUES
             (1,'a','x','','waiting'),(2,'a','x','','manual'),(3,'a','x','','changed');
         INSERT INTO outbox_forwards(id,source) VALUES(1,1),(3,3);
         INSERT INTO outbox_content(id,reply,images) VALUES(2,2,0);",
    )
    .execute(&db.0)
    .await?;
    // 4 and 5 are referenced by nothing; 3 only by a row that will never send.
    assert_eq!(db.expire_before(100).await?, 3);
    let left: Vec<i64> = sqlx::query_scalar("SELECT id FROM messages ORDER BY id")
        .fetch_all(&db.0)
        .await?;
    assert_eq!(left, [1, 2]);
    let states: Vec<String> = sqlx::query_scalar("SELECT state FROM outbox ORDER BY id")
        .fetch_all(&db.0)
        .await?;
    assert_eq!(states, ["waiting", "manual", "changed"]);
    Ok(())
}

#[tokio::test]
async fn expiry_runs_in_batches_prunes_seen_posts_and_returns_pages() -> Result<()> {
    let tmp = tempfile::tempdir().unwrap();
    let db = History::open(&tmp.path().join("expire.db")).await?;
    let mode: i64 = sqlx::query_scalar("PRAGMA auto_vacuum")
        .fetch_one(&db.0)
        .await?;
    assert_eq!(mode, 2, "new files use incremental auto-vacuum");
    sqlx::raw_sql(
        "INSERT INTO conversations(thread,peer_json) VALUES('a','{}');
         WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i<12001)
         INSERT INTO messages(id,thread,packet,body,sent_at)
         SELECT i,'a',i,printf('%.200c', 'x'),i FROM n;
         INSERT INTO message_rows(id,thread,packet,body,sent_at,status)
             VALUES(12002,'a','p','pending',1,'pending');
         INSERT INTO received_posts(thread,author,post,seen_at)
             VALUES('a','b','old',5),('a','b','new',20000);",
    )
    .execute(&db.0)
    .await?;
    assert_eq!(db.expire_before(12_001).await?, 12_000);
    let left: Vec<i64> = sqlx::query_scalar("SELECT id FROM messages ORDER BY id")
        .fetch_all(&db.0)
        .await?;
    assert_eq!(left, [12_001, 12_002], "newer and pending rows stay");
    let posts: Vec<String> = sqlx::query_scalar("SELECT post FROM received_posts")
        .fetch_all(&db.0)
        .await?;
    assert_eq!(posts, ["new"]);
    let free: i64 = sqlx::query_scalar("PRAGMA freelist_count")
        .fetch_one(&db.0)
        .await?;
    assert_eq!(free, 0, "freed pages went back to the file system");
    db.close().await;
    Ok(())
}

#[tokio::test]
async fn settings_round_trip_and_stream_version_4_still_restores() -> Result<()> {
    let (_tmp, db) = sample().await?;
    db.store_card(2, "签名", Some(&[0, 159, 255])).await?;
    db.set_image_rule("a", "always", 4).await?;
    db.set_download_dir(Some("D:\\收件")).await?;
    db.save_phrase(None, "工作", "archived").await?;
    let mut header = None;
    let mut batches = Vec::new();
    db.backup_blocks(|block| {
        match block {
            ArchiveBlock::Manifest(h) => header = Some(h.clone()),
            ArchiveBlock::Rows { json, .. } => batches.push(json.to_owned()),
        }
        Ok(())
    })
    .await?;
    let header = header.unwrap();
    assert_eq!(header.blocks.len(), TABLES.len());
    db.store_card(0, "", None).await?;
    db.set_download_dir(None).await?;
    sqlx::query("DELETE FROM image_rules")
        .execute(&db.0)
        .await?;
    let mut iter = batches.iter();
    db.restore_blocks(&header, || iter.next().ok_or(Error::Archive))
        .await?;
    assert_eq!(
        db.own_card().await?,
        (2, "签名".into(), Some(vec![0, 159, 255]))
    );
    assert_eq!(db.image_rule("a").await?, Some(("always".into(), 4)));
    assert_eq!(db.download_dir().await?.as_deref(), Some("D:\\收件"));
    assert!(db.phrases().await?.iter().any(|p| p.body == "archived"));

    // A version 4 stream (history only) keeps the current settings.
    let mut old = header.clone();
    old.version = 4;
    let history: u64 = old.blocks[..HISTORY].iter().sum();
    old.blocks.truncate(HISTORY);
    old.bytes = batches[..history as usize]
        .iter()
        .map(|b| b.len() as u64)
        .sum();
    db.save_phrase(None, "local", "newer").await?;
    let mut iter = batches[..history as usize].iter();
    db.restore_blocks(&old, || iter.next().ok_or(Error::Archive))
        .await?;
    assert!(db.phrases().await?.iter().any(|p| p.body == "newer"));
    assert_eq!(db.marks().await?.len(), 6);
    // The block counts must match the version.
    old.version = 5;
    assert!(old.validate().is_err());
    Ok(())
}

#[tokio::test]
async fn another_installation_restores_only_into_an_empty_one() -> Result<()> {
    let (_tmp, source) = sample().await?;
    let data = source.backup().await?;
    let device: String = sqlx::query_scalar("SELECT device FROM installation")
        .fetch_one(&source.0)
        .await?;
    let tmp = tempfile::tempdir().unwrap();
    let fresh = History::open(&tmp.path().join("fresh.db")).await?;
    sqlx::raw_sql(
        "INSERT INTO conversations(thread,peer_json) VALUES('z','{}');
         INSERT INTO messages(id,thread,packet,body,sent_at) VALUES(1,'z','1','mine',1);",
    )
    .execute(&fresh.0)
    .await?;
    let before = fresh.backup().await?;
    assert!(matches!(
        fresh.restore(&data).await,
        Err(Error::ArchiveOtherInstall)
    ));
    assert_eq!(before, fresh.backup().await?);
    sqlx::query("DELETE FROM messages")
        .execute(&fresh.0)
        .await?;
    fresh.restore(&data).await?;
    let adopted: String = sqlx::query_scalar("SELECT device FROM installation")
        .fetch_one(&fresh.0)
        .await?;
    assert_eq!(adopted, device, "the restored history keeps its identity");
    assert_eq!(fresh.marks().await?.len(), 6);
    Ok(())
}

async fn found(db: &History, text: &str) -> Result<Vec<i64>> {
    Ok(
        sqlx::query_scalar(
            "SELECT rowid FROM message_fts WHERE message_fts MATCH ? ORDER BY rowid",
        )
        .bind(format!("\"{text}\""))
        .fetch_all(&db.0)
        .await?,
    )
}

async fn search_triggers(db: &History) -> Result<i64> {
    Ok(sqlx::query_scalar(
        "SELECT count(*) FROM sqlite_master WHERE type='trigger'
         AND name IN ('search_insert','search_delete')",
    )
    .fetch_one(&db.0)
    .await?)
}

#[tokio::test]
async fn restore_rebuilds_search_once_and_keeps_it_on_failure() -> Result<()> {
    let (_tmp, db) = sample().await?;
    let mut header = None;
    let mut blocks = Vec::new();
    db.backup_blocks(|block| {
        match block {
            ArchiveBlock::Manifest(m) => header = Some(m.clone()),
            ArchiveBlock::Rows { json, .. } => blocks.push(json.to_owned()),
        }
        Ok(())
    })
    .await?;
    let header = header.unwrap();
    sqlx::raw_sql(
        "UPDATE messages SET body='replaced text' WHERE id=1;
         INSERT INTO messages(id,thread,packet,body,sent_at) VALUES(9,'a','9','only local',9);",
    )
    .execute(&db.0)
    .await?;

    // A source failing halfway rolls back the cleared index and triggers too.
    let mut left = blocks.len() / 2;
    let mut feed = blocks.iter();
    let failed = db
        .restore_blocks(&header, || {
            if left == 0 {
                return Err(Error::Archive);
            }
            left -= 1;
            Ok(feed.next().unwrap().as_bytes())
        })
        .await;
    assert!(failed.is_err());
    assert_eq!(search_triggers(&db).await?, 2);
    assert_eq!(found(&db, "only local").await?, [9]);
    assert_eq!(found(&db, "replaced").await?, [1]);

    let mut feed = blocks.iter();
    db.restore_blocks(&header, || Ok(feed.next().unwrap().as_bytes()))
        .await?;
    assert_eq!(search_triggers(&db).await?, 2);
    assert_eq!(found(&db, "past").await?, [1]);
    assert_eq!(found(&db, "future").await?, [2]);
    assert!(found(&db, "only local").await?.is_empty());
    assert!(found(&db, "replaced").await?.is_empty());
    // New messages after the restore are indexed and removable again.
    sqlx::raw_sql(
        "INSERT INTO messages(id,thread,packet,body,sent_at) VALUES(10,'a','10','after restore',10);
         DELETE FROM messages WHERE id=2;",
    )
    .execute(&db.0)
    .await?;
    assert_eq!(found(&db, "after restore").await?, [10]);
    assert!(found(&db, "future").await?.is_empty());
    sqlx::query("INSERT INTO message_fts(message_fts) VALUES('integrity-check')")
        .execute(&db.0)
        .await?;
    Ok(())
}
