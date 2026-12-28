use super::{AttachmentFailure, Schedule, SubmissionMode, TextSubmission};
use crate::{History, Result, journal};
use utalk_domain::Peer;

#[tokio::test]
async fn only_the_current_unsubmitted_automatic_attachment_can_be_rearmed() -> Result<()> {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("file.bin");
    let file = crate::snapshot(path, 4, None);
    let db = History::open(&tmp.path().join("released.db")).await?;
    let mut p = Peer::nwt_device("192.0.2.9:2425".parse().unwrap());
    p.nwt_uid = Some("a".repeat(32));
    let key = journal::peer_key(&p)?;
    for manual in [false, true] {
        let id = db
            .schedule_files(
                &key,
                &p,
                std::slice::from_ref(&file),
                Schedule {
                    manual,
                    ..Default::default()
                },
            )
            .await?[0];
        assert!(
            db.claim_attachment(
                &key,
                &p,
                id,
                "first",
                if manual {
                    SubmissionMode::Manual
                } else {
                    SubmissionMode::Automatic
                }
            )
            .await?
        );
        db.release_unsubmitted_attachment("first").await?;
        let row = db.queued_texts(&key).await?.pop().unwrap();
        if manual {
            assert_eq!(row.state, "sending");
            assert_eq!(row.file.unwrap().attempts, 1);
            continue;
        }
        assert_eq!(row.state, "waiting");
        assert_eq!(row.file.unwrap().attempts, 0);
        assert!(
            db.claim_attachment(&key, &p, id, "next", SubmissionMode::Automatic)
                .await?
        );
        db.release_unsubmitted_attachment("first").await?;
        assert_eq!(db.queued_texts(&key).await?[0].state, "sending");
        db.attachment_rejected("next", AttachmentFailure::Unknown)
            .await?;
        db.release_unsubmitted_attachment("next").await?;
        assert_eq!(db.queued_texts(&key).await?[0].state, "unknown");
    }
    Ok(())
}

#[tokio::test]
async fn file_projection_excludes_text_and_submitted_offers_and_expires_only_files() -> Result<()> {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("file.bin");
    let file = crate::snapshot(path, 4, None);
    let db = History::open(&tmp.path().join("queue.db")).await?;
    let mut p = Peer::nwt_device("192.0.2.9:2425".parse().unwrap());
    p.nwt_uid = Some("a".repeat(32));
    let key = journal::peer_key(&p)?;
    db.enqueue_text(&key, &p, "text").await?;
    let ids = db
        .schedule_files(&key, &p, &[file.clone(), file], Schedule::default())
        .await?;
    assert!(
        db.claim_attachment(&key, &p, ids[0], "first", SubmissionMode::Automatic)
            .await?
    );
    sqlx::query("UPDATE outbox SET expires_ms=1000 WHERE state='waiting'")
        .execute(&db.0)
        .await?;
    assert_eq!(db.queued_thread_keys().await?, [key.as_str()]);
    let files = db.queued_files().await?;
    assert_eq!(files.len(), 1);
    assert_eq!(files[0].id, ids[1]);
    assert_eq!(files[0].state, "expired");
    assert_eq!(files[0].file.as_ref().unwrap().size, 4);
    let state: String = sqlx::query_scalar("SELECT state FROM outbox WHERE body='text'")
        .fetch_one(&db.0)
        .await?;
    assert_eq!(state, "waiting");
    let rows = db.queued_texts(&key).await?;
    assert_eq!(rows.len(), 3);
    assert_eq!(rows[0].state, "expired");
    assert_eq!(rows[1].state, "sending");
    Ok(())
}

#[tokio::test]
async fn mcp_text_requires_its_own_claim_and_cannot_be_edited_into_a_desktop_send() -> Result<()> {
    let tmp = tempfile::tempdir().unwrap();
    let db = History::open(&tmp.path().join("queue.db")).await?;
    let mut p = Peer::nwt_device("192.0.2.9:2425".parse().unwrap());
    p.nwt_uid = Some("a".repeat(32));
    let key = journal::peer_key(&p)?;
    let send_id = "b".repeat(32);
    let id = db.queue_mcp_text(&key, &p, "MCP", &send_id, 900).await?;
    assert!(
        db.queue_mcp_text(&key, &p, "again", &send_id, 900)
            .await
            .is_err()
    );
    assert_eq!(db.mcp_waiting().await?, [(send_id.clone(), key.clone())]);
    assert!(db.claim_mcp_text(&key, &p, &send_id).await?.is_none());
    p.native_chat = true;
    let mut moved = p.clone();
    moved.addr.set_port(2426);
    assert!(db.claim_mcp_text(&key, &moved, &send_id).await?.is_none());
    assert!(
        db.claim_mcp_text(&key, &p, &"c".repeat(32))
            .await?
            .is_none()
    );
    assert!(db.claim_scheduled(&key, &p, Some(id)).await?.is_none());
    let edit = Schedule {
        id: Some(id),
        ..Default::default()
    };
    assert!(db.schedule_text(&key, &p, "desktop", edit).await.is_err());

    db.enqueue_text(&key, &p, "desktop").await?;
    let rows = db.queued_texts(&key).await?;
    assert!(rows[0].mcp && !rows[1].mcp);
    let (desktop, body) = db.claim_text(&key, &p).await?.unwrap();
    assert_eq!(body, "desktop");
    db.finish_queued(desktop, TextSubmission::Accepted).await?;
    assert!(db.claim_text(&key, &p).await?.is_none());
    let (a, b) = tokio::join!(
        db.claim_mcp_text(&key, &p, &send_id),
        db.claim_mcp_text(&key, &p, &send_id)
    );
    let claims: Vec<_> = [a?, b?].into_iter().flatten().collect();
    assert_eq!(claims, [(id, "MCP".to_string())]);
    assert!(!db.cancel_mcp_text(&send_id).await?);
    assert!(db.mcp_waiting().await?.is_empty());
    db.release_unsubmitted_text(id).await?;
    assert!(db.cancel_mcp_text(&send_id).await?);
    assert!(!db.cancel_mcp_text(&send_id).await?);
    assert!(db.queued_texts(&key).await?.is_empty());
    Ok(())
}

#[tokio::test]
async fn broker_can_only_claim_the_first_eligible_item_for_its_device() -> Result<()> {
    let tmp = tempfile::tempdir().unwrap();
    let db = History::open(&tmp.path().join("shared.db")).await?;
    let mut p = Peer::nwt_device("192.0.2.9:2425".parse().unwrap());
    p.nwt_uid = Some("a".repeat(32));
    p.native_chat = true;
    let key = journal::peer_key(&p)?;
    let folder = crate::snapshot(tmp.path().join("folder"), 4, Some(1));
    let blocked = db
        .schedule_files(&key, &p, &[folder], Schedule::default())
        .await?[0];
    let (a, b) = ("a".repeat(32), "b".repeat(32));
    let first = db.queue_mcp_text(&key, &p, "same", &a, 3600).await?;
    let second = db.queue_mcp_text(&key, &p, "same", &b, 3600).await?;
    assert!(db.claim_mcp_text(&key, &p, &a).await?.is_none());
    db.cancel_text(&key, blocked).await?;
    assert!(db.claim_mcp_text(&key, &p, &b).await?.is_none());
    assert_eq!(db.claim_mcp_text(&key, &p, &a).await?.unwrap().0, first);
    db.finish_queued(first, TextSubmission::Unknown).await?;
    assert_eq!(db.claim_mcp_text(&key, &p, &b).await?.unwrap().0, second);
    db.finish_queued(second, TextSubmission::Accepted).await?;
    assert!(!db.has_pending(&key).await?);
    assert_eq!(db.queued_texts(&key).await?[0].state, "unknown");
    Ok(())
}

#[tokio::test]
async fn only_desktop_intent_survives_a_restart_and_expired_mcp_rows_never_dispatch() -> Result<()>
{
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("restart.db");
    let db = History::open(&path).await?;
    let mut p = Peer::nwt_device("127.0.0.1:65123".parse().unwrap());
    let key = journal::ECHO_KEY;
    assert!(db.enqueue_text(key, &p, "unverified").await.is_err());
    p.fingerprint = Some("e".repeat(64));
    let mut external = p.clone();
    external.addr = "192.0.2.2:2450".parse().unwrap();
    assert!(db.enqueue_text(key, &external, "wrong").await.is_err());
    let first = "1".repeat(32);
    let second = "2".repeat(32);
    let third = "3".repeat(32);
    assert!(
        db.queue_mcp_text(key, &p, "no ttl", &first, 0)
            .await
            .is_err()
    );
    let id = db.queue_mcp_text(key, &p, "cancelled", &first, 60).await?;
    db.cancel_text(key, id).await?;
    assert!(db.mcp_waiting().await?.is_empty());
    db.queue_mcp_text(key, &p, "expired", &first, 60).await?;
    sqlx::query("UPDATE outbox SET expires_ms=(unixepoch()-1)*1000 WHERE expires_ms IS NOT NULL")
        .execute(&db.0)
        .await?;
    assert!(db.mcp_waiting().await?.is_empty());
    assert!(db.claim_mcp_text(key, &p, &first).await?.is_none());
    db.queue_mcp_text(key, &p, "ambiguous", &second, 60).await?;
    assert!(db.claim_mcp_text(key, &p, &second).await?.is_some());
    db.enqueue_text(key, &p, "desktop").await?;
    db.queue_mcp_text(key, &p, "waiting", &third, 60).await?;
    db.close().await;

    let db = History::open(&path).await?;
    let rows = db.queued_texts(key).await?;
    assert_eq!(rows.len(), 2);
    assert!(rows[0].mcp);
    assert_eq!(rows[0].state, "unknown");
    assert!(db.mcp_waiting().await?.is_empty());
    p.addr.set_port(65124);
    assert_eq!(db.claim_text(key, &p).await?.unwrap().1, "desktop");
    Ok(())
}
