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
             (1,'past task',1),(2,'future task',4102444800000),(3,'no due date',NULL);",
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
    assert!(
        db.phrases()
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
    for (version, tables) in [(1, 10), (2, 11)] {
        let mut legacy: Archive = serde_json::from_slice(&safety)?;
        legacy.version = version;
        legacy.rows.truncate(tables);
        db.restore(&serde_json::to_vec(&legacy)?).await?;
        assert!(db.marks().await?.is_empty());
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
    *broken.rows.last_mut().unwrap() = r#"[[999,"missing message",null,0]]"#.into();
    sqlx::query("UPDATE messages SET body='newer' WHERE id=1")
        .execute(&db.0)
        .await?;
    let before = db.backup().await?;
    assert!(db.restore(&serde_json::to_vec(&broken)?).await.is_err());
    assert_eq!(before, db.backup().await?);
    Ok(())
}
