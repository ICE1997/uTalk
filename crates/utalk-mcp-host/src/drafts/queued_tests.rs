//! Exercise the real secure transport while controlling the broker's view of
//! presence. No external client, manually granted scope, or background timer.
use super::*;
use crate::tests::{Events, call, config, pair, secret};
use utalk_core::Event;

struct Offline {
    _dir: tempfile::TempDir,
    bridge: Bridge,
    sender: Handle,
    receiver: Handle,
    events: Events,
    token: String,
    scope: String,
    key: String,
    peer: Peer,
}

impl Offline {
    async fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let db = History::open(&dir.path().join("offline.db")).await.unwrap();
        let b = Bridge::load(dir.path(), db, std::env::current_exe().unwrap(), || {
            Some((0, Policy::default()))
        });
        b.toggle(true).await.unwrap();
        let rights = Rights {
            all_conversations: true,
            can_group: true,
            can_members: true,
            can_attach: true,
            any_file: true,
            ..Rights::default()
        };
        let grant = b
            .authorize(None, "Codex".into(), vec![], 7, true, rights)
            .await
            .unwrap();
        let token = secret(&config(&grant));
        let (key, sender, receiver, events) = pair(&b).await;
        b.bind_handle(sender.clone());
        let peer = b.online_peer(&key).unwrap();
        b.observe(&Notice::Offline {
            key: key.clone(),
            last_seen: Some(now()),
        });
        let contacts = call(&b, &token, "list_contacts", json!({})).await.unwrap();
        let contact = &contacts["items"][0];
        assert_eq!(contact["online"], false);
        let scope = contact["conversation_id"].as_str().unwrap().to_string();
        Self {
            _dir: dir,
            bridge: b,
            sender,
            receiver,
            events,
            token,
            scope,
            key,
            peer,
        }
    }

    async fn send(&self, request: &str) -> Value {
        call(
            &self.bridge,
            &self.token,
            "send_message",
            json!({"conversation_id":self.scope,"request_id":request,"text":request}),
        )
        .await
        .unwrap()
    }

    async fn status(&self, item: &Value) -> Value {
        call(
            &self.bridge,
            &self.token,
            "get_send_status",
            json!({"send_id":item["send_id"]}),
        )
        .await
        .unwrap()["status"]
            .clone()
    }

    async fn online(&self, peer: Peer) {
        self.bridge.observe(&Notice::Online {
            key: self.key.clone(),
            peer,
        });
        self.bridge.store.flush_offline().await;
    }

    fn expire(&self, item: &Value) {
        let mut l = self.bridge.store.live.lock().unwrap();
        let d = l.find_draft(item["send_id"].as_str().unwrap()).unwrap();
        d.created_at -= queued::TTL.as_millis() as i64;
    }

    async fn during_handoff(&self, item: &Value, change: impl FnOnce()) {
        let store = &self.bridge.store;
        let guard = store.changes.lock().await;
        let interrupt = async {
            // submit() waits for changes after the SQLite claim. Don't rely on
            // timing or allow a test to pass by interrupting before the handoff.
            loop {
                let submitting = store
                    .live
                    .lock()
                    .unwrap()
                    .find_draft(item["send_id"].as_str().unwrap())
                    .unwrap()
                    .status
                    == Status::Preparing;
                if submitting {
                    break;
                }
                tokio::task::yield_now().await;
            }
            assert_eq!(
                store.db.queued_texts(&self.key).await.unwrap()[0].state,
                "sending"
            );
            change();
            drop(guard);
        };
        tokio::time::timeout(Duration::from_secs(5), async {
            tokio::join!(self.online(self.peer.clone()), interrupt);
        })
        .await
        .unwrap();
    }

    async fn finish(mut self) {
        assert!(
            self.bridge
                .store
                .db
                .queued_texts(&self.key)
                .await
                .unwrap()
                .is_empty()
        );
        self.sender.stop().await.unwrap();
        self.receiver.stop().await.unwrap();
        while let Some(event) = self.events.recv().await {
            assert!(!matches!(
                event,
                Event::Incoming { .. } | Event::Reply { .. }
            ));
        }
        self.bridge.shutdown();
        self.bridge.store.db.close().await;
    }
}

#[tokio::test]
async fn offline_direct_send_survives_repeated_requests_and_dispatches_once() {
    let mut f = Offline::new().await;
    let first = f.send("once").await;
    assert_eq!(first["status"], "queued");
    assert_eq!(f.send("once").await, first);
    f.bridge.store.flush_offline().await;
    let rows = f.bridge.store.db.queued_texts(&f.key).await.unwrap();
    assert_eq!(rows.len(), 1);
    assert!(rows[0].mcp);
    assert_eq!(rows[0].body, "once");
    assert_eq!(f.status(&first).await, "queued");
    // Simulate a wait longer than the ordinary one-hour result retention.
    // SQLite keeps a future deadline and the broker checks both of its clocks.
    {
        let mut l = f.bridge.store.live.lock().unwrap();
        let d = l.find_draft(first["send_id"].as_str().unwrap()).unwrap();
        let wait = Duration::from_secs(2 * 3600);
        if let Some(earlier) = d.created.checked_sub(wait) {
            d.created = earlier;
        }
        d.created_at -= wait.as_millis() as i64;
    }
    f.online(f.peer.clone()).await;
    f.online(f.peer.clone()).await;
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if let Event::Incoming { text, .. } = f.events.recv().await.unwrap() {
                assert_eq!(text, "once");
                break;
            }
        }
        while f.status(&first).await != "delivered" {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();
    let repeat = f.send("once").await;
    assert_eq!(repeat["send_id"], first["send_id"]);
    assert_eq!(repeat["status"], "delivered");
    f.finish().await;
}

#[tokio::test]
async fn online_direct_broker_waits_for_desktop_folder_and_keeps_grant_ownership() {
    let mut f = Offline::new().await;
    f.online(f.peer.clone()).await;
    let folder = f._dir.path().join("blocked");
    std::fs::create_dir(&folder).unwrap();
    let path = folder.join("one.txt");
    std::fs::write(&path, "synthetic").unwrap();
    let files = utalk_service::outbox::prepare_choices(vec![folder])
        .await
        .unwrap();
    let db = &f.bridge.store.db;
    let folder_id = db
        .schedule_files(&f.key, &f.peer, &files, Default::default())
        .await
        .unwrap()[0];
    let queued = f.send("after_folder").await;
    assert_eq!(queued["status"], "queued");
    assert_eq!(f.send("after_folder").await, queued);
    // An online-only attachment cannot switch to a desktop-owned task.
    let attempt = call(
        &f.bridge,
        &f.token,
        "send_attachment",
        json!({"conversation_id": f.scope, "path":path, "kind":"file", "request_id":"attachment"}),
    )
    .await;
    assert_eq!(attempt.unwrap_err(), PENDING);
    f.online(f.peer.clone()).await;
    let rows = db.queued_texts(&f.key).await.unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].id, folder_id);
    assert!(rows[1].mcp && rows[1].state == "waiting");
    db.cancel_text(&f.key, folder_id).await.unwrap();
    f.bridge.store.flush_offline().await;
    f.bridge.store.flush_offline().await;
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            match f.events.recv().await.unwrap() {
                Event::Incoming { text, .. } => {
                    assert_eq!(text, "after_folder");
                    break;
                }
                Event::Transfer { .. } => panic!("attachment skipped the queue"),
                _ => {}
            }
        }
    })
    .await
    .unwrap();
    f.finish().await;
}

#[tokio::test]
async fn queued_classic_text_survives_discovery_without_a_native_text_channel() {
    let mut f = Offline::new().await;
    let mut peer = f.peer.clone();
    peer.client = utalk_core::Client::Nwt;
    peer.fingerprint = None;
    peer.nwt_uid = Some("a".repeat(32));
    peer.nwt_thread = true;
    peer.native_chat = true;
    f.key = utalk_storage::journal::peer_key(&peer).unwrap();
    let grant = f.bridge.store.authenticate(&f.token).unwrap().0;
    f.scope = grant.scope_for(&f.key).unwrap().id;
    f.online(peer.clone()).await;
    let db = &f.bridge.store.db;
    db.enqueue_text(&f.key, &peer, "first").await.unwrap();
    let waiting = f.send("native").await;
    assert_eq!(waiting["status"], "queued");
    peer.native_chat = false;
    f.online(peer).await;
    assert_eq!(f.status(&waiting).await, "queued");
    let rows = db.queued_texts(&f.key).await.unwrap();
    assert_eq!(rows.len(), 2);
    assert!(rows[1].mcp);
    for row in rows.iter().rev() {
        db.cancel_text(&f.key, row.id).await.unwrap();
    }
    f.finish().await;
}

#[tokio::test]
async fn revoke_during_an_online_backlog_never_leaves_a_sendable_desktop_copy() {
    let f = Offline::new().await;
    f.online(f.peer.clone()).await;
    let db = &f.bridge.store.db;
    db.enqueue_text(&f.key, &f.peer, "first").await.unwrap();
    assert_eq!(f.send("revoked").await["status"], "queued");
    let client = f.bridge.store.authenticate(&f.token).unwrap().0;
    f.bridge.revoke(&client.id).unwrap();
    f.bridge.store.flush_offline().await;
    let remaining = db.queued_texts(&f.key).await.unwrap();
    assert_eq!(remaining.len(), 1);
    assert_eq!(remaining[0].body, "first");
    db.cancel_text(&f.key, remaining[0].id).await.unwrap();
    f.finish().await;
}

#[tokio::test]
async fn cancelled_or_revoked_offline_text_cannot_reach_a_reused_endpoint() {
    let f = Offline::new().await;
    let b = &f.bridge;
    let cancelled = f.send("cancelled").await;
    let id = b.store.db.queued_texts(&f.key).await.unwrap()[0].id;
    b.store.db.cancel_text(&f.key, id).await.unwrap();
    b.store.flush_offline().await;
    assert_eq!(f.status(&cancelled).await, "cancelled");
    let waiting = f.send("revoked").await;
    assert_eq!(waiting["status"], "queued");
    // Even a stale directory key pointing at the same port cannot substitute
    // a different secure fingerprint for the stored recipient.
    let mut other = f.peer.clone();
    other.fingerprint = Some("0".repeat(64));
    f.online(other).await;
    assert_eq!(f.status(&waiting).await, "queued");
    assert_eq!(b.store.db.mcp_waiting().await.unwrap().len(), 1);
    let grant = b.store.authenticate(&f.token).unwrap().0;
    b.revoke(&grant.id).unwrap();
    f.online(f.peer.clone()).await;
    assert!(call(b, &f.token, "list_sends", json!({})).await.is_err());
    f.finish().await;
}

#[tokio::test]
async fn broker_deadline_stops_submission_even_if_the_sqlite_deadline_has_not_passed() {
    let f = Offline::new().await;
    let item = f.send("expired").await;
    f.expire(&item);
    f.online(f.peer.clone()).await;
    assert_eq!(f.status(&item).await, "expired");
    f.finish().await;
}

#[tokio::test]
async fn deadline_during_handoff_expires_an_already_claimed_text() {
    let f = Offline::new().await;
    let item = f.send("handoff_expiry").await;
    f.during_handoff(&item, || f.expire(&item)).await;
    assert_eq!(f.status(&item).await, "expired");
    f.finish().await;
}

#[tokio::test]
async fn revocation_during_handoff_stops_an_already_claimed_text() {
    let f = Offline::new().await;
    let b = &f.bridge;
    let item = f.send("handoff").await;
    let grant = b.store.authenticate(&f.token).unwrap().0;
    f.during_handoff(&item, || {
        b.revoke(&grant.id).unwrap();
    })
    .await;
    f.finish().await;
}

/// A restart forgets every in-memory record. The kept ones must still answer
/// a send_id and a repeated request_id without sending anything again.
#[tokio::test]
async fn send_records_and_request_ids_survive_a_restart() {
    let f = Offline::new().await;
    let queued = f.send("restart-queued").await;
    assert_eq!(queued["status"], "queued");
    assert_eq!(queued["kind"], "text");
    let db = f.bridge.store.db.clone();
    f.bridge.store.sync_sends().await;
    // Wait for the listener to release the socket, as a quit would.
    f.bridge.toggle(false).await.unwrap();
    f.bridge.shutdown();

    let b = Bridge::load(
        f._dir.path(),
        db.clone(),
        std::env::current_exe().unwrap(),
        || Some((0, Policy::default())),
    );
    b.toggle(true).await.unwrap();
    b.bind_handle(f.sender.clone());
    let id = queued["send_id"].as_str().unwrap();
    // The previous run's wait ended with it: nothing is left to send.
    let status = call(&b, &f.token, "get_send_status", json!({"send_id":id}))
        .await
        .unwrap();
    assert_eq!(status["status"], "cancelled", "{status}");
    assert_eq!(status["conversation_id"], f.scope);
    let request =
        json!({"conversation_id":f.scope,"request_id":"restart-queued","text":"restart-queued"});
    let again = call(&b, &f.token, "send_message", request).await.unwrap();
    assert_eq!(again["send_id"], id);
    assert!(
        b.store.live.lock().unwrap().drafts.is_empty(),
        "nothing was sent again"
    );
    let other = json!({"conversation_id":f.scope,"request_id":"restart-queued","text":"changed"});
    let conflict = call(&b, &f.token, "send_message", other).await.unwrap_err();
    assert!(conflict.contains("request_id"), "{conflict}");
    let list = call(&b, &f.token, "list_sends", json!({})).await.unwrap();
    assert_eq!(list["items"][0]["send_id"], id, "{list}");
    assert!(
        db.queued_texts(&f.key)
            .await
            .unwrap()
            .iter()
            .all(|r| !r.mcp || r.body != "restart-queued" || r.state != "queued")
    );

    // A revoked client can no longer read its records.
    let client = b.store.authenticate(&f.token).unwrap().0;
    b.revoke(&client.id).unwrap();
    assert!(
        call(&b, &f.token, "get_send_status", json!({"send_id":id}))
            .await
            .is_err()
    );
    b.shutdown();
}
