use super::*;
use crate::{History, journal::peer_key, outbox::SubmissionMode};
use serde_json::json;
use tokio::time::timeout;
use utalk_domain::Peer;

fn peer() -> Peer {
    let mut peer = Peer::nwt_device("192.0.2.9:2425".parse().unwrap());
    peer.nwt_uid = Some("a".repeat(32));
    peer
}

async fn offer(journal: &mut Journal, uid: &str) -> Result<Transfer> {
    let peer = peer();
    journal.online(peer.clone()).await?;
    let mut item: Transfer = serde_json::from_value(json!({
        "uid": uid, "packet": 42, "addr": peer.addr,
        "file": {"id":1, "name":"offer.txt", "size":3, "modified":10, "image":false},
        "done":0, "outgoing":true, "stage":"waiting"
    }))?;
    assert!(matches!(
        journal.transfer(item.clone()).await?,
        Some(Notice::Message { .. })
    ));
    item.stage = Stage::Completed;
    item.done = 3;
    Ok(item)
}

#[tokio::test]
async fn single_offer_and_completion_survive_temporary_write_failures() -> Result<()> {
    let tmp = tempfile::tempdir().unwrap();
    let db = History::open(&tmp.path().join("temporary.db")).await?;
    let mut journal = Journal::new(db.clone(), None);
    // The engine does not repeat either event. Drop the fault while the
    // original future is pending, without calling transfer a second time.
    sqlx::query("CREATE TRIGGER fail_offer BEFORE INSERT ON attachments BEGIN SELECT raise(ABORT,'test'); END")
        .execute(&db.0).await?;
    let item = {
        let first = offer(&mut journal, "once");
        tokio::pin!(first);
        assert!(
            timeout(Duration::from_millis(25), &mut first)
                .await
                .is_err()
        );
        sqlx::query("DROP TRIGGER fail_offer")
            .execute(&db.0)
            .await?;
        first.await?
    };
    sqlx::query("CREATE TRIGGER fail_finish BEFORE UPDATE ON attachments BEGIN SELECT raise(ABORT,'test'); END")
        .execute(&db.0).await?;
    let completion = journal.transfer(item);
    tokio::pin!(completion);
    assert!(
        timeout(Duration::from_millis(25), &mut completion)
            .await
            .is_err()
    );
    assert_eq!(db.transfer("once").await?.stage, Stage::Waiting);
    sqlx::query("DROP TRIGGER fail_finish")
        .execute(&db.0)
        .await?;
    assert!(matches!(completion.await?, Some(Notice::Transfer { .. })));
    assert_eq!(db.transfer("once").await?.stage, Stage::Completed);
    let rows: i64 = sqlx::query_scalar("SELECT count(*) FROM messages")
        .fetch_one(&db.0)
        .await?;
    assert_eq!(rows, 1);
    Ok(())
}

#[tokio::test]
async fn completion_waits_for_another_writer_without_blocking_readers() -> Result<()> {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("busy.db");
    let db = History::open(&path).await?;
    let mut journal = Journal::new(db.clone(), None);
    let item = offer(&mut journal, "direct").await?;
    let mut writer = db.0.begin_with("BEGIN IMMEDIATE").await?;
    sqlx::query("UPDATE quick_replies SET body='busy' WHERE id=1")
        .execute(&mut *writer)
        .await?;

    let completion = journal.transfer(item);
    tokio::pin!(completion);
    assert!(
        timeout(Duration::from_millis(50), &mut completion)
            .await
            .is_err()
    );
    assert_eq!(db.transfer("direct").await?.stage, Stage::Waiting);
    writer.commit().await?;
    assert!(matches!(completion.await?, Some(Notice::Transfer { .. })));
    db.close().await;
    let reopened = History::open(&path).await?;
    assert_eq!(reopened.transfer("direct").await?.stage, Stage::Completed);
    let status: String = sqlx::query_scalar("SELECT status FROM messages")
        .fetch_one(&reopened.0)
        .await?;
    assert_eq!(status, "delivered");
    Ok(())
}

#[tokio::test]
async fn concurrent_phrase_updates_leave_no_waiting_files() -> Result<()> {
    let tmp = tempfile::tempdir().unwrap();
    let db = History::open(&tmp.path().join("parallel.db")).await?;
    let mut journal = Journal::new(db.clone(), None);
    let mut files = Vec::new();
    for n in 0..80 {
        files.push(offer(&mut journal, &n.to_string()).await?);
    }
    let completions = async {
        for item in &mut files {
            db.finish_file(item).await?;
        }
        Ok::<_, Error>(())
    };
    let updates = async {
        for n in 0..320 {
            db.save_phrase(Some(1), "test", &n.to_string()).await?;
        }
        Ok::<_, Error>(())
    };
    tokio::try_join!(completions, updates)?;
    let completed: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM messages m JOIN attachments a ON a.message_id=m.id
         WHERE m.status='delivered' AND json_extract(a.data,'$.stage')='completed'",
    )
    .fetch_one(&db.0)
    .await?;
    assert_eq!(completed, 80);
    Ok(())
}

#[tokio::test]
async fn failed_attachment_update_preserves_claim_and_route_until_commit() -> Result<()> {
    for interrupted in [true, false] {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("claim.db");
        let db = History::open(&path).await?;
        let mut journal = Journal::new(db.clone(), None);
        let peer = peer();
        let key = peer_key(&peer)?;
        let file = crate::snapshot(tmp.path().join("offer.txt"), 3, None);
        let id = db
            .schedule_files(&key, &peer, &[file], Default::default())
            .await?[0];
        assert!(
            db.claim_attachment(&key, &peer, id, "claim", SubmissionMode::Automatic)
                .await?
        );
        let mut item = offer(&mut journal, "claim").await?;
        if interrupted {
            item.stage = Stage::Cancelled;
            item.interrupted = true;
            item.done = 1;
        }
        // Fail the final write, after changes to the message and claim.
        sqlx::query("CREATE TRIGGER abort_write BEFORE UPDATE ON attachments BEGIN SELECT raise(ABORT,'test'); END")
            .execute(&db.0).await?;
        assert!(matches!(
            journal.transfer(item.clone()).await,
            Err(Error::Database(_))
        ));
        assert_eq!(db.transfer("claim").await?.stage, Stage::Waiting);
        let status: String = sqlx::query_scalar("SELECT status FROM messages")
            .fetch_one(&db.0)
            .await?;
        assert_eq!(status, "pending");
        assert_eq!(db.queued_texts(&key).await?[0].state, "sending");
        assert!(
            !db.claim_attachment(&key, &peer, id, "duplicate", SubmissionMode::Automatic)
                .await?
        );
        sqlx::query("DROP TRIGGER abort_write")
            .execute(&db.0)
            .await?;
        assert!(matches!(
            journal.transfer(item.clone()).await?,
            Some(Notice::Transfer { .. })
        ));
        assert!(!journal.transfers.contains_key("claim"));
        db.close().await;

        let db = History::open(&path).await?;
        let transfer = db.transfer("claim").await?;
        assert_eq!(transfer.stage, item.stage);
        assert_eq!(transfer.outbox_managed, interrupted);
        let remaining = db.queued_texts(&key).await?;
        if interrupted {
            assert_eq!(remaining.len(), 1);
            assert_eq!(remaining[0].state, "waiting");
            assert_eq!(remaining[0].file.as_ref().unwrap().attempts, 1);
        } else {
            assert!(remaining.is_empty());
        }
    }
    Ok(())
}
