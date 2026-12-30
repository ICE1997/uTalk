//! MCP send records across runs: what a restart settles, what expires and
//! when a request_id is free again.
use utalk_storage::History;
use utalk_storage::mcp_sends::{RETENTION_MS, SendRecord};

const NOW: i64 = 1_800_000_000_000;

fn record(id: &str, owner: &str, request: Option<&str>, status: &str, at: i64) -> SendRecord {
    SendRecord {
        send_id: id.into(),
        owner: owner.into(),
        request_id: request.map(Into::into),
        digest: [7; 32],
        thread: "peer:test".into(),
        conversation: "c1".into(),
        kind: "file".into(),
        tool: "send_attachment".into(),
        status: status.into(),
        transfer_uid: None,
        message_id: None,
        created_at: at,
        expires_at: at + 900_000,
    }
}

#[tokio::test]
async fn a_restart_settles_open_records_and_drops_old_or_orphaned_ones() {
    let tmp = tempfile::tempdir().unwrap();
    let db = History::open(&tmp.path().join("history.sqlite3"))
        .await
        .unwrap();
    let owners = ["a".to_string()];
    for r in [
        record("sending", "a", Some("r1"), "sending", NOW - 1000),
        record("queued", "a", Some("r2"), "queued", NOW - 1000),
        record("sent", "a", None, "sent", NOW - 1000),
        record("old", "a", Some("r3"), "delivered", NOW - RETENTION_MS - 1),
        record("revoked", "b", Some("r1"), "sent", NOW - 1000),
    ] {
        db.save_mcp_send(&r, r.created_at).await.unwrap();
    }
    db.settle_mcp_sends(&owners, NOW).await.unwrap();
    let status = |id: &'static str| {
        let db = db.clone();
        async move { db.mcp_send("a", id, NOW).await.unwrap().map(|r| r.status) }
    };
    // Submission may have reached the network: unknown, never resent.
    assert_eq!(status("sending").await.as_deref(), Some("unknown"));
    // The previous run's offline wait ended with it.
    assert_eq!(status("queued").await.as_deref(), Some("cancelled"));
    assert_eq!(status("sent").await.as_deref(), Some("sent"));
    assert_eq!(status("old").await, None);
    assert!(db.mcp_send("b", "revoked", NOW).await.unwrap().is_none());
    let found = db
        .mcp_send_by_request("a", "r1", NOW)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(found.send_id, "sending");
    assert_eq!(found.digest, [7; 32]);
    let list = db.mcp_sends("a", 50, NOW).await.unwrap();
    assert_eq!(list.len(), 3);

    // Updates keep the links already found.
    let mut linked = record("sent", "a", None, "sent", NOW - 1000);
    linked.message_id = Some(42);
    db.save_mcp_send(&linked, NOW).await.unwrap();
    linked.message_id = None;
    linked.status = "delivered".into();
    db.save_mcp_send(&linked, NOW).await.unwrap();
    let kept = db.mcp_send("a", "sent", NOW).await.unwrap().unwrap();
    assert_eq!(
        (kept.status.as_str(), kept.message_id),
        ("delivered", Some(42))
    );

    // A live request_id belongs to one send; an expired one is free again.
    let clash = record("clash", "a", Some("r2"), "sending", NOW);
    assert!(db.save_mcp_send(&clash, NOW).await.is_err());
    let later = NOW + RETENTION_MS;
    let clash = record("clash", "a", Some("r2"), "sending", later);
    db.save_mcp_send(&clash, later).await.unwrap();
    let reused = db
        .mcp_send_by_request("a", "r2", later)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(reused.send_id, "clash");
    db.close().await;
}
