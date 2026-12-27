use super::*;
use crate::mcp::tests::{call, config, expect_reply, pair, secret, seed};
use std::sync::atomic::{AtomicBool, Ordering};

struct Fixture {
    _dir: tempfile::TempDir,
    bridge: Bridge,
    locked: Arc<AtomicBool>,
}
impl Fixture {
    async fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let db = History::open(&dir.path().join("test.sqlite"))
            .await
            .unwrap();
        let locked = Arc::new(AtomicBool::new(false));
        let state = locked.clone();
        let bridge = Bridge::load(
            dir.path(),
            db,
            std::env::current_exe().unwrap(),
            move || (!state.load(Ordering::Relaxed)).then(|| (0, Policy::default())),
        );
        bridge.toggle(true).await.unwrap();
        Self {
            bridge,
            locked,
            _dir: dir,
        }
    }
    async fn authorize(&self, name: &str, key: &str) -> (String, String, String) {
        let result = self
            .bridge
            .grant(None, name.into(), vec![key.into()], 7, true)
            .await
            .unwrap();
        let token = secret(&config(&result));
        let (client, _) = self.bridge.store.authenticate(&token).unwrap();
        (token, client.id, client.scopes[0].id.clone())
    }
    async fn close(self) {
        self.bridge.shutdown();
        self.bridge.store.db.close().await;
    }
}

#[tokio::test]
async fn grants_default_to_read_only_and_sends_never_cross_clients() {
    let f = Fixture::new().await;
    let b = &f.bridge;
    let key = seed(b, 4191, "收件人", "原始消息").await;
    let (token, id, scope) = f.authorize("A", &key).await;
    let (other, _, second) = f.authorize("B", &key).await;
    let mut legacy =
        serde_json::to_value(&b.store.live.lock().unwrap().registry.grants[0]).unwrap();
    legacy.as_object_mut().unwrap().remove("can_draft");
    assert!(
        !serde_json::from_value::<Grant>(legacy)
            .unwrap()
            .can_send_direct
    );
    let propose = json!({"conversation_id":scope,"text":"保密内容","request_id":"P1"});
    for args in [
        json!({"conversation_id":second,"text":"跨客户端"}),
        json!({"conversation_id":scope,"text":"正文","approved":true}),
        json!({"conversation_id":scope,"text":"\u{202e}ab"}),
        json!({"conversation_id":scope,"text":"字".repeat(2001)}),
        json!({"conversation_id":scope,"text":"\t\n"}),
        json!({"conversation_id":scope,"text":"x","request_id":"❌"}),
    ] {
        assert!(call(b, &token, "send_message", args).await.is_err());
    }
    let draft = stage(b, &token, "send_message", propose.clone())
        .await
        .unwrap();
    let args = json!({"send_id":draft["send_id"]});
    assert_eq!(
        stage(b, &token, "send_message", propose.clone())
            .await
            .unwrap(),
        draft
    );
    assert!(!draft.to_string().contains("保密"));
    for command in [
        "get_send_status",
        "cancel_draft",
        "mcp_approve",
        "approve",
        "send_message",
    ] {
        assert!(call(b, &other, command, args.clone()).await.is_err());
    }
    assert_eq!(
        call(b, &other, "list_sends", json!({})).await.unwrap()["items"],
        json!([])
    );
    assert_eq!(b.desktop_drafts().unwrap()[0]["text"], "保密内容");
    assert!(!b.status().to_string().contains("保密"));
    assert!(
        !serde_json::to_string(&b.store.live.lock().unwrap().registry)
            .unwrap()
            .contains("保密")
    );
    let another = json!({"conversation_id":scope,"text":"其他正文","request_id":"P2"});
    stage(b, &token, "send_message", another).await.unwrap();
    for (text, request) in [("保密内容", "P2"), ("其他正文", "P1"), ("保密内容", "P3")]
    {
        assert!(
            call(
                b,
                &token,
                "send_message",
                json!({"conversation_id":scope,"text":text,"request_id":request})
            )
            .await
            .is_err()
        );
    }
    assert_eq!(b.desktop_drafts().unwrap().len(), 2);
    assert!(call(b, &token, "cancel_draft", args).await.is_err());
    b.grant(Some(id.clone()), "A".into(), vec![key.clone()], 7, false)
        .await
        .unwrap();
    assert!(b.desktop_drafts().unwrap().is_empty());
    assert!(
        stage(b, &token, "send_message", propose.clone())
            .await
            .is_err()
    );
    b.grant(Some(id.clone()), "A".into(), vec![key], 7, true)
        .await
        .unwrap();
    stage(b, &token, "send_message", propose.clone())
        .await
        .unwrap();
    b.reset_credentials(&id).unwrap();
    assert!(b.desktop_drafts().unwrap().is_empty());
    assert!(call(b, &token, "send_message", propose).await.is_err());
    f.close().await;
}

#[tokio::test]
async fn full_client_queue_allows_idempotent_reads_but_no_duplicate_submission() {
    let f = Fixture::new().await;
    let b = &f.bridge;
    let key = seed(b, 4195, "收件人", "测试原文").await;
    let (token, _, scope) = f.authorize("A", &key).await;
    let (other, _, second) = f.authorize("B", &key).await;
    let request = |scope: &str, id: usize, text: usize| json!({"conversation_id":scope,"request_id":format!("r{id}"),"text":format!("正文{text}")});
    let mut records = Vec::new();
    for i in 0..8 {
        records.push(
            stage(b, &token, "send_message", request(&scope, i, i))
                .await
                .unwrap(),
        );
    }
    let mut implicit = request(&scope, 0, 0);
    implicit.as_object_mut().unwrap().remove("request_id");
    for args in [request(&scope, 0, 0), implicit] {
        assert_eq!(
            stage(b, &token, "send_message", args).await.unwrap(),
            records[0]
        );
    }
    for (args, reason) in [
        (request(&scope, 0, 9), "request_id 已对应另一条请求"),
        (
            request(&scope, 9, 0),
            "已存在相同的发送请求，请使用原 request_id 查询",
        ),
        (request(&scope, 9, 9), "并发提交过多，请稍后重试"),
    ] {
        assert_eq!(
            stage(b, &token, "send_message", args).await.unwrap_err(),
            reason
        );
    }
    let separate = stage(b, &other, "send_message", request(&second, 0, 0))
        .await
        .unwrap();
    assert_ne!(separate["send_id"], records[0]["send_id"]);
    assert_eq!(b.desktop_drafts().unwrap().len(), 9);
    f.close().await;
}

#[tokio::test]
async fn expired_locked_disconnected_and_removed_sources_are_never_sent() {
    let f = Fixture::new().await;
    let b = &f.bridge;
    let key = seed(b, 4192, "项目成员", "即将删除的来源").await;
    let (token, _, scope) = f.authorize("A", &key).await;
    let reply = json!({"reference":format!("utalk:{scope}:1"),"text":"引用回复"});
    let draft = stage(b, &token, "send_reply", reply.clone()).await.unwrap();
    let send_id = draft["send_id"].as_str().unwrap();
    assert_eq!(b.desktop_drafts().unwrap()[0]["source"], 1);
    f.locked.store(true, Ordering::Relaxed);
    assert!(b.desktop_drafts().is_err());
    assert!(call(b, &token, "list_sends", json!({})).await.is_err());
    assert!(
        call(b, &token, "get_send_status", json!({"send_id":send_id}))
            .await
            .is_err()
    );
    f.locked.store(false, Ordering::Relaxed);
    b.change_messages(&key, utalk_storage::Change::Delete { ids: vec![1] })
        .await
        .unwrap();
    assert!(b.desktop_drafts().unwrap().is_empty());
    assert!(call(b, &token, "send_reply", reply).await.is_err());
    let propose = json!({"conversation_id":scope,"text":"正文"});
    let draft = stage(b, &token, "send_message", propose.clone())
        .await
        .unwrap();
    b.store.live.lock().unwrap().drafts[0].created -= TTL;
    assert_eq!(b.desktop_drafts().unwrap()[0]["status"], "expired");
    assert!(draft["send_id"].is_string());
    stage(b, &token, "send_message", propose.clone())
        .await
        .unwrap();
    b.observe(&Notice::Offline {
        key: key.clone(),
        last_seen: None,
    });
    assert_eq!(b.desktop_drafts().unwrap()[0]["status"], "cancelled");
    // The interrupted request remains cancelled; only a fresh operation queues.
    assert_eq!(
        call(b, &token, "send_message", propose).await.unwrap()["status"],
        "cancelled"
    );
    b.toggle(false).await.unwrap();
    assert!(b.desktop_drafts().unwrap().is_empty());
    f.close().await;
}

#[tokio::test]
async fn native_identity_and_recall_invalidate_proposals_without_falling_back_to_ipmsg() {
    use utalk_storage::journal::peer_key;
    let f = Fixture::new().await;
    let b = &f.bridge;
    let temp = seed(b, 4193, "经典版", "原始文字").await;
    let mut peer = b
        .store
        .live
        .lock()
        .unwrap()
        .online
        .get(&temp)
        .unwrap()
        .clone();
    peer.fingerprint = None;
    peer.client = utalk_core::Client::Nwt;
    peer.nwt_uid = Some("a".repeat(32));
    peer.nwt_thread = true;
    let key = peer_key(&peer).unwrap();
    b.observe(&Notice::Online {
        key: key.clone(),
        peer: peer.clone(),
    });
    let (token, _, scope) = f.authorize("单聊", &key).await;
    let proposal = json!({"conversation_id":scope,"text":"内容"});
    assert!(
        call(b, &token, "send_message", proposal.clone())
            .await
            .is_err()
    );
    peer.native_chat = true;
    b.observe(&Notice::Online {
        key: key.clone(),
        peer: peer.clone(),
    });
    stage(b, &token, "send_message", proposal).await.unwrap();
    assert_eq!(b.desktop_drafts().unwrap()[0]["protocol"], "内网通原生");
    peer.nwt_uid = Some("b".repeat(32));
    b.observe(&Notice::Online {
        key: peer_key(&peer).unwrap(),
        peer,
    });
    assert_eq!(b.desktop_drafts().unwrap()[0]["status"], "cancelled");
    let second = seed(b, 4194, "同事", "同事的消息").await;
    let (token, _, id) = f.authorize("引用", &second).await;
    let proposal = json!({"reference":format!("utalk:{id}:2"),"text":"引用即将撤回的消息"});
    stage(b, &token, "send_reply", proposal).await.unwrap();
    let mut message = b.store.db.get_message(&second, 2).await.unwrap();
    message.recalled = true;
    b.observe(&Notice::Revised {
        key: second,
        message,
    });
    assert_eq!(
        call(b, &token, "list_sends", json!({})).await.unwrap()["items"],
        json!([])
    );
    f.close().await;
}

#[tokio::test]
async fn repeated_requests_send_one_authorized_body() {
    let f = Fixture::new().await;
    let b = &f.bridge;
    let (key, sender, receiver, mut events) = pair(b).await;
    b.bind_handle(sender.clone());
    let (token, client, scope) = f.authorize("AI", &key).await;
    let args =
        json!({"reference":format!("utalk:{scope}:1"),"text":"直接发送","request_id":"once"});
    f.locked.store(true, Ordering::Relaxed);
    assert!(call(b, &token, "send_reply", args.clone()).await.is_err());
    f.locked.store(false, Ordering::Relaxed);
    let send = || call(b, &token, "send_reply", args.clone());
    let (a, c) = tokio::join!(send(), send());
    let id = a.unwrap()["send_id"].clone();
    assert!(id.is_string());
    assert_eq!(c.unwrap()["send_id"], id);
    expect_reply(&mut events, "直接发送").await;
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let result = send().await.unwrap();
            assert_eq!(result["send_id"], id);
            assert!(!result.to_string().contains("直接发送"));
            if result["status"] == "delivered" {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();
    assert!(
        call(
            b,
            &token,
            "send_reply",
            json!({"reference":format!("utalk:{scope}:1"),"text":"改写","request_id":"once"})
        )
        .await
        .is_err()
    );
    b.revoke(&client).unwrap();
    assert!(send().await.is_err());
    sender.stop().await.unwrap();
    receiver.stop().await.unwrap();
    while let Some(e) = events.recv().await {
        assert!(!matches!(
            e,
            utalk_core::Event::Incoming { .. } | utalk_core::Event::Reply { .. }
        ));
    }
    f.close().await;
}
