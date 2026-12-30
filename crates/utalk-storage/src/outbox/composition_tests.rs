use super::{
    Entry, Next, QueuedInline, Schedule,
    SubmissionMode::{Automatic, Manual},
    TextSubmission,
};
use crate::{Change, Error, History, Result, journal::peer_key, snapshot};
use utalk_domain::Peer;

fn classic() -> Peer {
    let mut peer = Peer::nwt_device("192.0.2.9:2425".parse().unwrap());
    peer.nwt_uid = Some("a".repeat(32));
    peer.native_chat = true;
    peer.native_file_port = Some(9012);
    peer
}

fn text(reply: Option<i64>) -> Entry {
    Entry::Text {
        text: "私有待发文字".into(),
        reply,
    }
}

fn png() -> QueuedInline {
    QueuedInline::Png(
        b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR\0\0\0\x01\0\0\0\x01\x08\x04\0\0\0\xb5\x1c\x0c\x02\0\0\0\x0bIDATx\xdac\xfc\xff\x1f\0\x03\x03\x02\0\xee\xd9\x93b\0\0\0\0IEND\xaeB\x60\x82"
            .to_vec(),
    )
}

fn rich(reply: Option<i64>) -> Entry {
    Entry::Rich {
        parts: vec![
            QueuedInline::Text("图前".into()),
            png(),
            QueuedInline::Text("图后".into()),
        ],
        reply,
    }
}

async fn stored_images(db: &History) -> Result<i64> {
    Ok(
        sqlx::query_scalar("SELECT count(*) FROM outbox_inline WHERE png IS NOT NULL")
            .fetch_one(&db.0)
            .await?,
    )
}

#[tokio::test]
async fn source_changes_wake_exactly_the_dependent_destinations() -> Result<()> {
    let tmp = tempfile::tempdir().unwrap();
    let db = History::open(&tmp.path().join("source-changes.sqlite")).await?;
    let a = classic();
    let mut b = classic();
    b.addr.set_port(2426);
    let (first, second) = (peer_key(&a)?, peer_key(&b)?);
    let mut ids = vec![];
    for packet in 1..=5 {
        ids.push(
            db.append("room:local", &a, packet, "source".into(), false, None)
                .await?
                .id,
        );
    }
    let destinations = [
        (&a, &first, vec![ids[0], ids[1], ids[2]]),
        (&b, &second, vec![ids[3], ids[4]]),
    ];
    for (peer, key, sources) in destinations {
        let links: Vec<_> = sources.iter().map(|id| vec![*id]).collect();
        db.schedule_forward(
            key,
            peer,
            &vec![text(None); links.len()],
            "room:local",
            &links,
        )
        .await?;
    }
    let deletion = Change::Delete {
        ids: vec![ids[0], ids[1]],
    };
    assert_eq!(
        db.change_with_destinations("room:local", deletion).await?,
        [first.as_str()]
    );
    assert!(
        db.change_with_destinations("elsewhere", Change::Clear { through: ids[4] })
            .await?
            .is_empty()
    );
    assert_eq!(
        db.change_with_destinations("room:local", Change::Clear { through: ids[2] })
            .await?,
        [first.as_str()]
    );
    assert!(!db.has_pending(&first).await?);
    assert!(db.has_pending(&second).await?);
    assert!(db.recalled_destinations(&ids[3..]).await?.is_empty());
    for id in &ids[3..] {
        sqlx::query("INSERT OR IGNORE INTO message_context(id) VALUES(?)")
            .bind(id)
            .execute(&db.0)
            .await?;
        sqlx::query("UPDATE message_context SET recalled=1 WHERE id=?")
            .bind(id)
            .execute(&db.0)
            .await?;
    }
    assert_eq!(
        db.recalled_destinations(&ids[3..4]).await?,
        [second.as_str()]
    );
    assert_eq!(
        db.recalled_destinations(&ids[3..]).await?,
        [second.as_str()]
    );
    assert!(!db.has_pending(&second).await?);
    Ok(())
}

#[tokio::test]
async fn forwarding_links_are_atomic_and_invalidate_only_affected_rows() -> Result<()> {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("forward.sqlite");
    let db = History::open(&path).await?;
    let peer = classic();
    let key = peer_key(&peer)?;
    let a = db
        .append("source", &peer, 1, "one".into(), false, None)
        .await?
        .id;
    let b = db
        .append("source", &peer, 2, "two".into(), false, None)
        .await?
        .id;
    let jobs = [
        text(None),
        rich(None),
        Entry::File(snapshot(tmp.path().join("private.bin"), 7, None)),
    ];
    for (origin, sources) in [
        ("wrong", [vec![a], vec![a, b], vec![b]]),
        ("source", [vec![a], vec![a, b], vec![b + 1]]),
    ] {
        assert!(
            db.schedule_forward(&key, &peer, &jobs, origin, &sources)
                .await
                .is_err()
        );
        assert!(db.queued_texts(&key).await?.is_empty());
        assert_eq!(stored_images(&db).await?, 0);
    }
    let ids = db
        .schedule_forward(
            &key,
            &peer,
            &jobs,
            "source",
            &[vec![a], vec![a, b], vec![b]],
        )
        .await?;
    db.close().await;
    let db = History::open(&path).await?;
    let rows = db.queued_texts(&key).await?;
    assert_eq!(rows.len(), 3);
    assert!(rows.iter().all(|r| r.forwarded && r.expires.is_some()));
    assert_eq!(db.claim_text(&key, &peer).await?.unwrap().0, ids[0]);
    sqlx::query("INSERT OR IGNORE INTO message_context(id) VALUES(?)")
        .bind(a)
        .execute(&db.0)
        .await?;
    sqlx::query("UPDATE message_context SET recalled=1 WHERE id=?")
        .bind(a)
        .execute(&db.0)
        .await?;
    let rows = db.queued_texts(&key).await?;
    assert_eq!(
        rows.iter().map(|r| r.state.as_str()).collect::<Vec<_>>(),
        ["sending", "changed", "waiting"]
    );
    assert_eq!(stored_images(&db).await?, 0);
    db.release_unsubmitted_text(ids[0]).await?;
    sqlx::query("DELETE FROM messages WHERE id=?")
        .bind(b)
        .execute(&db.0)
        .await?;
    assert!(
        db.queued_texts(&key)
            .await?
            .iter()
            .all(|r| r.state == "changed")
    );
    assert!(db.claim_text(&key, &peer).await?.is_none());
    for id in ids {
        db.cancel_text(&key, id).await?;
    }
    let links: i64 = sqlx::query_scalar("SELECT count(*) FROM outbox_forwards")
        .fetch_one(&db.0)
        .await?;
    assert_eq!(links, 0);
    Ok(())
}

#[tokio::test]
async fn ordered_composition_survives_restart_without_exposing_images_or_paths() -> Result<()> {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("ordered.sqlite");
    let db = History::open(&path).await?;
    let mut peer = classic();
    let key = peer_key(&peer)?;
    let reply = db
        .append(&key, &peer, 9, "quoted".into(), false, None)
        .await?
        .id;
    let entries = [
        Entry::Rich {
            parts: vec![
                png(),
                QueuedInline::Text("图文正文".into()),
                QueuedInline::Picture(snapshot(tmp.path().join("private.jpg"), 5, None)),
            ],
            reply: Some(reply),
        },
        Entry::File(snapshot(tmp.path().join("private.bin"), 7, None)),
        text(None),
    ];
    peer.native_chat = false;
    peer.native_file_port = None;
    let ids = db.schedule_composition(&key, &peer, &entries).await?;
    let rows = db.queued_texts(&key).await?;
    assert_eq!(rows.iter().map(|r| r.id).collect::<Vec<_>>(), ids);
    assert_eq!(rows[0].body, "[图片]图文正文[图片]");
    assert_eq!(rows[0].images, 2);
    assert_eq!(rows[0].reply, Some(reply));
    assert!(rows[0].file.is_none());
    assert!(rows[1].file.is_some());
    assert!(rows[0].expires.is_some() && rows.iter().all(|r| r.expires == rows[0].expires));
    assert!(!serde_json::to_string(&rows)?.contains("private.jpg"));
    let backup = db.backup().await?;
    for private in ["private.jpg", "private.bin", "私有待发文字", "图文正文"] {
        assert!(!String::from_utf8_lossy(&backup).contains(private));
    }
    assert!(matches!(
        db.restore(&backup).await,
        Err(Error::PendingTexts)
    ));
    db.close().await;

    let db = History::open(&path).await?;
    let next = Some((ids[0], Next::Rich { images: true }));
    assert_eq!(db.next_pending(&key, &peer, (false, false)).await?, next);
    assert!(
        db.claim_content(&key, &peer, ids[0], Automatic)
            .await?
            .is_none()
    );
    peer.native_chat = true;
    assert!(
        db.claim_content(&key, &peer, ids[0], Automatic)
            .await?
            .is_none()
    );
    peer.native_file_port = Some(9012);
    assert!(
        db.claim_scheduled(&key, &peer, Some(ids[0]))
            .await?
            .is_none()
    );
    assert!(
        db.schedule_text(
            &key,
            &peer,
            "overwrite",
            Schedule {
                id: Some(ids[0]),
                ..Default::default()
            }
        )
        .await
        .is_err()
    );
    let (a, b) = tokio::join!(
        db.claim_content(&key, &peer, ids[0], Automatic),
        db.claim_content(&key, &peer, ids[0], Automatic)
    );
    let claims: Vec<_> = [a?, b?].into_iter().flatten().collect();
    assert_eq!(claims, &entries[..1]);
    assert!(db.cancel_text(&key, ids[0]).await.is_err());
    db.release_unsubmitted_text(ids[0]).await?;
    assert_eq!(db.next_pending(&key, &peer, (false, false)).await?, next);
    assert_eq!(
        db.claim_content(&key, &peer, ids[0], Automatic)
            .await?
            .as_ref(),
        Some(&entries[0])
    );
    db.finish_queued(ids[0], TextSubmission::Accepted).await?;
    assert_eq!(stored_images(&db).await?, 0);
    assert_eq!(
        db.next_pending(&key, &peer, (false, false)).await?,
        Some((
            ids[1],
            Next::File {
                folder: false,
                attempts: 0
            }
        ))
    );
    assert_eq!(db.pending_files(&key, &peer, None).await?[0].0, ids[1]);
    db.cancel_text(&key, ids[1]).await?;
    assert_eq!(
        db.next_pending(&key, &peer, (false, false)).await?,
        Some((ids[2], Next::Text))
    );
    assert_eq!(db.claim_text(&key, &peer).await?.unwrap().0, ids[2]);
    Ok(())
}

#[tokio::test]
async fn quoted_text_keeps_its_reference_and_cannot_fall_back_to_plain_text() -> Result<()> {
    let tmp = tempfile::tempdir().unwrap();
    let db = History::open(&tmp.path().join("quoted.sqlite")).await?;
    let mut peer = classic();
    peer.node = Some("node".into());
    let key = peer_key(&peer)?;
    let original = db
        .append(&key, &peer, 42, "original".into(), false, None)
        .await?
        .id;
    let quoted = text(Some(original));
    let id = db
        .schedule_composition(&key, &peer, std::slice::from_ref(&quoted))
        .await?[0];
    assert_eq!(
        db.next_pending(&key, &peer, (false, false)).await?,
        Some((id, Next::Rich { images: false }))
    );
    assert_eq!(db.queued_texts(&key).await?[0].expires, None);
    assert!(db.claim_text(&key, &peer).await?.is_none());
    assert!(db.claim_scheduled(&key, &peer, Some(id)).await?.is_none());
    let edit = Schedule {
        id: Some(id),
        manual: true,
        ttl: None,
    };
    db.schedule_text(&key, &peer, "edited", edit).await?;
    let rows = db.queued_texts(&key).await?;
    assert_eq!(rows[0].body_limit, Some(4096 - 8 - 3));
    assert!(!serde_json::to_string(&rows)?.contains("original"));
    assert!(!db.has_pending(&key).await?);
    assert!(
        db.claim_content(&key, &peer, id, Automatic)
            .await?
            .is_none()
    );
    assert_eq!(
        db.claim_content(&key, &peer, id, Manual).await?,
        Some(Entry::Text {
            text: "edited".into(),
            reply: Some(original)
        })
    );
    db.finish_queued(id, TextSubmission::Failed).await?;
    let images = db
        .schedule_composition(&key, &peer, &[rich(Some(original)), rich(Some(original))])
        .await?;
    assert!(
        db.claim_content(&key, &peer, images[0], Automatic)
            .await?
            .is_some()
    );
    db.redact(&key, "node", "42", false).await?;
    assert_eq!(stored_images(&db).await?, 1);
    db.release_unsubmitted_text(images[0]).await?;
    assert!(
        db.queued_texts(&key)
            .await?
            .iter()
            .all(|row| row.state == "changed" && row.body_limit.is_none())
    );
    assert_eq!(stored_images(&db).await?, 0);
    assert!(db.claim_content(&key, &peer, id, Manual).await?.is_none());
    assert!(
        db.claim_content(&key, &peer, images[1], Manual)
            .await?
            .is_none()
    );
    assert!(
        db.schedule_composition(&key, &peer, &[quoted])
            .await
            .is_err()
    );

    let original = db
        .append(&key, &peer, 43, "delete".into(), false, None)
        .await?
        .id;
    db.schedule_composition(&key, &peer, &[rich(Some(original))])
        .await?;
    db.change(
        &key,
        Change::Delete {
            ids: vec![original],
        },
    )
    .await?;
    assert!(!db.has_pending(&key).await?);
    assert_eq!(stored_images(&db).await?, 0);
    Ok(())
}

#[tokio::test]
async fn native_quote_limit_applies_offline_and_failed_edits_leave_the_row_unchanged() -> Result<()>
{
    let tmp = tempfile::tempdir().unwrap();
    let db = History::open(&tmp.path().join("quote-limit.sqlite")).await?;
    let mut peer = classic();
    let key = peer_key(&peer)?;
    let original = db
        .append(&key, &peer, 42, "原文".repeat(80), false, None)
        .await?
        .id;
    peer.native_chat = false;
    let quoted = |len| Entry::Text {
        text: "🍎".repeat(len),
        reply: Some(original),
    };
    // 长原文只取前 120 字，加上引用格式共 123 字。
    let limit = 4096 - 123;
    let id = db
        .schedule_composition(&key, &peer, &[quoted(limit)])
        .await?[0];
    assert!(matches!(
        db.schedule_composition(&key, &peer, &[quoted(limit + 1)])
            .await,
        Err(Error::InvalidPending)
    ));
    let edit = Schedule {
        id: Some(id),
        manual: true,
        ttl: Some(3600),
    };
    assert!(matches!(
        db.schedule_text(&key, &peer, &"改".repeat(limit + 1), edit)
            .await,
        Err(Error::InvalidPending)
    ));
    let rows = db.queued_texts(&key).await?;
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].body, "🍎".repeat(limit));
    assert_eq!(rows[0].reply, Some(original));
    assert_eq!(rows[0].body_limit, Some(limit));
    assert_eq!(rows[0].state, "waiting");
    assert_eq!(rows[0].expires, None);
    db.schedule_text(&key, &peer, &"改".repeat(limit), edit)
        .await?;
    Ok(())
}

#[tokio::test]
async fn signed_reply_keeps_its_full_body_limit() -> Result<()> {
    let tmp = tempfile::tempdir().unwrap();
    let db = History::open(&tmp.path().join("signed.sqlite")).await?;
    let mut peer = classic();
    peer.nwt_uid = None;
    peer.native_chat = false;
    peer.fingerprint = Some("b".repeat(64));
    let key = peer_key(&peer)?;
    let original = db
        .append(&key, &peer, 42, "原文".into(), false, None)
        .await?
        .id;
    let entry = Entry::Text {
        text: "字".repeat(4096),
        reply: Some(original),
    };
    let id = db.schedule_composition(&key, &peer, &[entry]).await?[0];
    assert_eq!(db.queued_texts(&key).await?[0].body_limit, None);
    db.schedule_text(
        &key,
        &peer,
        &"改".repeat(4096),
        Schedule {
            id: Some(id),
            ..Default::default()
        },
    )
    .await?;
    Ok(())
}

#[tokio::test]
async fn native_rich_limit_sums_text_and_one_short_quote_without_image_labels() -> Result<()> {
    let tmp = tempfile::tempdir().unwrap();
    let db = History::open(&tmp.path().join("rich-limit.sqlite")).await?;
    let peer = classic();
    let key = peer_key(&peer)?;
    let original = db
        .append(&key, &peer, 42, "🍎\r\n好".into(), false, None)
        .await?
        .id;
    let rich = |reply, tail| Entry::Rich {
        parts: vec![
            png(),
            QueuedInline::Text("前".repeat(2000)),
            png(),
            QueuedInline::Text("后".repeat(tail)),
        ],
        reply,
    };
    for (reply, tail) in [(Some(original), 2089), (None, 2096)] {
        assert!(matches!(
            db.schedule_composition(&key, &peer, &[rich(reply, tail), rich(reply, tail + 1)])
                .await,
            Err(Error::InvalidPending)
        ));
        assert_eq!(stored_images(&db).await?, 0);
    }
    db.schedule_composition(&key, &peer, &[rich(Some(original), 2089), rich(None, 2096)])
        .await?;
    assert_eq!(stored_images(&db).await?, 4);
    Ok(())
}

#[tokio::test]
async fn a_bad_tail_or_racing_batch_never_leaves_a_partial_prefix() -> Result<()> {
    let tmp = tempfile::tempdir().unwrap();
    let db = History::open(&tmp.path().join("atomic.sqlite")).await?;
    let peer = classic();
    let key = peer_key(&peer)?;
    let other = db
        .append("other", &peer, 1, "elsewhere".into(), false, None)
        .await?
        .id;
    assert!(
        db.schedule_composition(&key, &peer, &[rich(None), text(Some(other))])
            .await
            .is_err()
    );
    assert!(db.queued_texts(&key).await?.is_empty());
    assert_eq!(stored_images(&db).await?, 0);
    for parts in [
        vec![png(); 17],
        vec![QueuedInline::Png(vec![0; 33])],
        vec![QueuedInline::Text("no images".into())],
    ] {
        assert!(
            db.schedule_composition(&key, &peer, &[Entry::Rich { parts, reply: None }])
                .await
                .is_err()
        );
    }
    db.schedule_composition(&key, &peer, &vec![text(None); 30])
        .await?;
    let batch = [rich(None), text(None)];
    let (a, b) = tokio::join!(
        db.schedule_composition(&key, &peer, &batch),
        db.schedule_composition(&key, &peer, &batch)
    );
    assert_ne!(a.is_ok(), b.is_ok());
    assert_eq!(db.queued_texts(&key).await?.len(), 32);
    assert_eq!(stored_images(&db).await?, 1);
    Ok(())
}

#[tokio::test]
async fn cancellation_expiry_unknown_and_changed_drop_payloads_and_never_replay() -> Result<()> {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("cleanup.sqlite");
    let db = History::open(&path).await?;
    let peer = classic();
    let key = peer_key(&peer)?;
    let ids = db
        .schedule_composition(&key, &peer, &vec![rich(None); 7])
        .await?;
    db.cancel_text(&key, ids[0]).await?;
    assert_eq!(db.cancel_pending_texts(&key, &ids[1..2]).await?, 1);
    for (id, result) in [
        (ids[2], TextSubmission::Changed),
        (ids[3], TextSubmission::Unknown),
    ] {
        assert!(
            db.claim_content(&key, &peer, id, Automatic)
                .await?
                .is_some()
        );
        db.finish_queued(id, result).await?;
    }
    assert_eq!(stored_images(&db).await?, 3);
    assert!(
        db.claim_content(&key, &peer, ids[4], Automatic)
            .await?
            .is_some()
    );
    sqlx::query("UPDATE outbox SET expires_ms=1000 WHERE id=?")
        .bind(ids[5])
        .execute(&db.0)
        .await?;
    assert!(
        db.claim_content(&key, &peer, ids[5], Manual)
            .await?
            .is_none()
    );
    db.close().await;

    let db = History::open(&path).await?;
    assert_eq!(stored_images(&db).await?, 1);
    let rows = db.queued_texts(&key).await?;
    let states: Vec<_> = rows.iter().map(|r| r.state.as_str()).collect();
    assert_eq!(
        states,
        ["changed", "unknown", "unknown", "expired", "waiting"]
    );
    for id in &ids[..6] {
        assert!(db.claim_content(&key, &peer, *id, Manual).await?.is_none());
    }
    assert_eq!(
        db.next_pending(&key, &peer, (true, true)).await?,
        Some((ids[6], Next::Rich { images: true }))
    );
    assert!(
        db.claim_content(&key, &peer, ids[6], Automatic)
            .await?
            .is_some()
    );
    sqlx::query("UPDATE outbox SET expires_ms=1000 WHERE id=?")
        .bind(ids[6])
        .execute(&db.0)
        .await?;
    db.release_unsubmitted_text(ids[6]).await?;
    assert_eq!(stored_images(&db).await?, 0);
    assert!(!db.has_pending(&key).await?);
    Ok(())
}

#[tokio::test]
async fn automatic_selection_respects_manual_edits_identity_mcp_and_retry_channels() -> Result<()> {
    let tmp = tempfile::tempdir().unwrap();
    let db = History::open(&tmp.path().join("channels.sqlite")).await?;
    let peer = classic();
    let key = peer_key(&peer)?;
    let mcp = db
        .queue_mcp_text(&key, &peer, "private", &"b".repeat(32), 3600)
        .await?;
    assert!(db.claim_content(&key, &peer, mcp, Manual).await?.is_none());
    assert!(db.claim_waiting_text(&key, &peer, mcp).await?.is_none());
    assert!(db.has_pending(&key).await?);
    assert_eq!(
        db.next_pending(&key, &peer, (false, false)).await?,
        Some((mcp, Next::Mcp))
    );
    assert!(db.cancel_mcp_text(&"b".repeat(32)).await?);
    let file = snapshot(tmp.path().join("ordinary"), 4, None);
    let folder = snapshot(tmp.path().join("folder"), 7, Some(3));
    let files = db
        .schedule_files(&key, &peer, &[file, folder], Schedule::default())
        .await?;
    sqlx::query("UPDATE outbox_files SET attempts=1")
        .execute(&db.0)
        .await?;
    assert!(!db.has_pending(&key).await?);
    assert!(
        db.next_pending(&key, &peer, (false, false))
            .await?
            .is_none()
    );
    assert_eq!(
        db.next_pending(&key, &peer, (true, true)).await?,
        Some((
            files[0],
            Next::File {
                folder: false,
                attempts: 1
            }
        ))
    );
    assert_eq!(
        db.next_pending(&key, &peer, (false, true)).await?,
        Some((
            files[1],
            Next::File {
                folder: true,
                attempts: 1
            }
        ))
    );
    let ids = db
        .schedule_composition(&key, &peer, &[text(None), rich(None), text(None)])
        .await?;
    assert!(db.has_pending(&key).await?);
    assert_eq!(
        db.next_pending(&key, &peer, (false, false)).await?,
        Some((ids[0], Next::Text))
    );
    let mut moved = peer.clone();
    moved.addr.set_port(2426);
    assert!(db.next_pending(&key, &moved, (true, true)).await?.is_none());
    assert!(
        db.claim_content(&key, &moved, ids[1], Manual)
            .await?
            .is_none()
    );
    db.schedule_text(
        &key,
        &peer,
        "manual",
        Schedule {
            id: Some(ids[0]),
            manual: true,
            ttl: None,
        },
    )
    .await?;
    assert!(db.claim_waiting_text(&key, &peer, ids[0]).await?.is_none());
    assert_eq!(
        db.next_pending(&key, &peer, (false, false)).await?,
        Some((ids[1], Next::Rich { images: true }))
    );
    assert_eq!(
        db.claim_scheduled(&key, &peer, Some(ids[0])).await?,
        Some((ids[0], "manual".into()))
    );
    db.cancel_text(&key, ids[1]).await?;
    assert_eq!(
        db.claim_waiting_text(&key, &peer, ids[2]).await?,
        Some((ids[2], "私有待发文字".into()))
    );
    db.finish_queued(ids[2], TextSubmission::Failed).await?;
    assert!(db.claim_waiting_text(&key, &peer, ids[2]).await?.is_none());
    Ok(())
}

#[tokio::test]
async fn migration_keeps_pre_deadline_rows_and_protects_content_from_old_readers() -> Result<()> {
    use sqlx::{Connection, SqliteConnection, sqlite::SqliteConnectOptions};
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("legacy.sqlite");
    let mut conn = SqliteConnection::connect_with(
        &SqliteConnectOptions::new()
            .filename(&path)
            .create_if_missing(true),
    )
    .await?;
    sqlx::query(
        "CREATE TABLE outbox(id INTEGER PRIMARY KEY AUTOINCREMENT, thread TEXT NOT NULL,
        identity TEXT NOT NULL, body TEXT NOT NULL, state TEXT NOT NULL DEFAULT 'waiting')",
    )
    .execute(&mut conn)
    .await?;
    let peer = classic();
    let key = peer_key(&peer)?;
    let original = super::recipient::text_target(&key, &peer, "old")?;
    sqlx::query("INSERT INTO outbox(thread,identity,body) VALUES(?,?,'old')")
        .bind(&key)
        .bind(&original)
        .execute(&mut conn)
        .await?;
    conn.close().await?;
    let db = History::open(&path).await?;
    db.schedule_composition(&key, &peer, &[rich(None), text(None)])
        .await?;
    let old: Vec<String> = sqlx::query_scalar(
        "SELECT body FROM outbox WHERE thread=? AND identity=? AND state='waiting' ORDER BY id",
    )
    .bind(&key)
    .bind(&original)
    .fetch_all(&db.0)
    .await?;
    assert_eq!(old, ["old", "私有待发文字"]);
    assert_eq!(db.queued_texts(&key).await?.len(), 3);
    Ok(())
}

#[tokio::test]
async fn every_queued_row_records_when_it_was_queued() -> Result<()> {
    let tmp = tempfile::tempdir().unwrap();
    let db = History::open(&tmp.path().join("queued-time.sqlite")).await?;
    let peer = classic();
    let key = peer_key(&peer)?;
    let before = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64;
    db.enqueue_text(&key, &peer, "稍后发送").await?;
    db.schedule_composition(&key, &peer, &[text(None)]).await?;
    let rows = db.queued_texts(&key).await?;
    assert_eq!(rows.len(), 2);
    for row in rows {
        let at = db.queued_ms(row.id).await?.expect("stamped");
        assert!((before - 1000..=before + 5000).contains(&at), "{at}");
    }
    assert_eq!(db.queued_ms(i64::MAX).await?, None);
    Ok(())
}
