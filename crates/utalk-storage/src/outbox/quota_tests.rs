use super::{Entry, Schedule, TextSubmission};
use crate::{Error, History, Result, journal::peer_key, snapshot};
use utalk_domain::Peer;

fn recipient() -> Peer {
    let mut peer = Peer::nwt_device("192.0.2.9:2425".parse().unwrap());
    peer.nwt_uid = Some("a".repeat(32));
    peer.native_chat = true;
    peer
}

fn text() -> Entry {
    Entry::Text {
        text: "排队".into(),
        reply: None,
    }
}

#[tokio::test]
async fn simultaneous_expiry_cancellation_and_submissions_never_overbook() -> Result<()> {
    let tmp = tempfile::tempdir().unwrap();
    let db = History::open(&tmp.path().join("concurrent.sqlite")).await?;
    let peer = recipient();
    let key = peer_key(&peer)?;
    let ids = db
        .schedule_composition(&key, &peer, &vec![text(); 32])
        .await?;
    sqlx::query("UPDATE outbox SET expires_ms=1000 WHERE id=?")
        .bind(ids[0])
        .execute(&db.0)
        .await?;
    let send_id = "b".repeat(32);
    let (desktop, mcp, event) = tokio::join!(
        db.enqueue_text(&key, &peer, "desktop"),
        db.queue_mcp_text(&key, &peer, "MCP", &send_id, 60),
        db.expire_window(0, 1),
    );
    assert_eq!(event?, [key.as_str()]);
    assert!(matches!(
        (desktop, mcp),
        (Ok(()), Err(Error::InvalidPending)) | (Err(Error::InvalidPending), Ok(_))
    ));
    assert_eq!(db.queued_texts(&key).await?.len(), 33);

    db.cancel_text(&key, ids[1]).await?;
    let file = snapshot(tmp.path().join("doc"), 3, None);
    let files = [file.clone(), file];
    let batch = [text(), text()];
    let (cancel, docs, parts) = tokio::join!(
        db.cancel_text(&key, ids[2]),
        db.schedule_files(&key, &peer, &files, Schedule::default()),
        db.schedule_composition(&key, &peer, &batch),
    );
    cancel?;
    let mut added = 0;
    for result in [docs, parts] {
        match result {
            Ok(ids) => {
                assert_eq!(ids.len(), 2);
                added += ids.len();
            }
            Err(Error::InvalidPending) => {}
            Err(e) => return Err(e),
        }
    }
    assert!(added <= 2);
    assert_eq!(db.queued_texts(&key).await?.len(), 31 + added);
    Ok(())
}

#[tokio::test]
async fn retention_removes_only_the_oldest_expired_items_in_that_thread() -> Result<()> {
    let tmp = tempfile::tempdir().unwrap();
    let db = History::open(&tmp.path().join("retention.sqlite")).await?;
    let peer = recipient();
    let key = peer_key(&peer)?;
    let mut other = recipient();
    other.addr.set_port(2426);
    let other_key = peer_key(&other)?;
    db.enqueue_text(&other_key, &other, "其他会话").await?;
    let file = snapshot(tmp.path().join("old"), 3, None);
    let ids = db
        .schedule_files(&key, &peer, &vec![file; 32], Schedule::default())
        .await?;
    sqlx::query("UPDATE outbox SET expires_ms=1000")
        .execute(&db.0)
        .await?;
    db.expire_window(0, 1).await?;
    for result in [
        TextSubmission::Unknown,
        TextSubmission::Failed,
        TextSubmission::Changed,
    ] {
        db.enqueue_text(&key, &peer, "未核对").await?;
        let (id, _) = db.claim_text(&key, &peer).await?.unwrap();
        db.finish_queued(id, result).await?;
    }
    db.enqueue_text(&key, &peer, "发送中").await?;
    let (sending, _) = db.claim_text(&key, &peer).await?.unwrap();
    db.schedule_composition(&key, &peer, &[text(), text()])
        .await?;
    sqlx::query("UPDATE outbox SET expires_ms=2000 WHERE state IN ('waiting','sending')")
        .execute(&db.0)
        .await?;
    // 定时过期和列表刷新都不应删除或重新认领其他状态的记录。
    db.expire_window(1, 2).await?;
    assert_eq!(db.queued_files().await?.len(), 30);
    let rows = db.queued_texts(&key).await?;
    assert_eq!(rows[0].id, ids[2]);
    assert_eq!(rows.len(), 36);
    assert_eq!(
        rows.iter()
            .filter(|r| r.state != "expired")
            .map(|r| r.state.as_str())
            .collect::<Vec<_>>(),
        ["unknown", "failed", "changed", "sending"]
    );
    assert_eq!(db.queued_texts(&other_key).await?.len(), 1);
    assert!(db.claim_text(&key, &peer).await?.is_none());
    db.release_unsubmitted_text(sending).await?;
    assert_eq!(db.queued_files().await?.len(), 29);
    assert!(db.claim_text(&key, &peer).await?.is_none());
    Ok(())
}

#[tokio::test]
async fn all_writers_share_slots_without_requiring_a_list_refresh() -> Result<()> {
    let tmp = tempfile::tempdir().unwrap();
    let db = History::open(&tmp.path().join("quota.sqlite")).await?;
    let peer = recipient();
    let key = peer_key(&peer)?;
    db.schedule_composition(&key, &peer, &vec![text(); 32])
        .await?;
    sqlx::query("UPDATE outbox SET expires_ms=1000")
        .execute(&db.0)
        .await?;

    // 不依赖列表/定时器执行过期处理。保留 32 条历史后仍能建满 32 条新任务。
    db.enqueue_text(&key, &peer, "新消息").await?;
    let file = snapshot(tmp.path().join("doc"), 3, None);
    let files = [file.clone(), file];
    db.schedule_files(&key, &peer, &files, Schedule::default())
        .await?;
    db.queue_mcp_text(&key, &peer, "MCP", &"b".repeat(32), 60)
        .await?;
    db.schedule_composition(&key, &peer, &vec![text(); 28])
        .await?;
    let rows = db.queued_texts(&key).await?;
    assert_eq!(rows.len(), 64);
    assert!(rows[..32].iter().all(|r| r.state == "expired"));
    assert!(rows[32..].iter().all(|r| r.state == "waiting"));
    assert!(matches!(
        db.enqueue_text(&key, &peer, "满").await,
        Err(Error::InvalidPending)
    ));
    assert!(matches!(
        db.queue_mcp_text(&key, &peer, "满", &"c".repeat(32), 60)
            .await,
        Err(Error::InvalidPending)
    ));
    db.cancel_text(&key, rows[32].id).await?;
    assert!(matches!(
        db.schedule_files(&key, &peer, &files, Schedule::default())
            .await,
        Err(Error::InvalidPending)
    ));
    assert!(matches!(
        db.schedule_composition(&key, &peer, &[text(), text()])
            .await,
        Err(Error::InvalidPending)
    ));
    assert_eq!(db.queued_files().await?.len(), 2);
    db.enqueue_text(&key, &peer, "剩余一个名额").await?;
    Ok(())
}
