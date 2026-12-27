//! A dynamic grant stores a selector, never a persisted copy of the address book.
//! Resolve opaque conversation IDs against the current directory on each call.
use super::{BAD_QUERY, Grant, STORAGE, Scope, Store, query};
use serde_json::Value;
use sha2::{Digest, Sha256};

impl Grant {
    pub(super) fn includes(&self, key: &str) -> bool {
        self.rights.all_conversations || self.scopes.iter().any(|s| s.key == key)
    }

    pub(super) fn scope_for(&self, key: &str) -> Option<Scope> {
        if !self.rights.all_conversations {
            return self.scopes.iter().find(|s| s.key == key).cloned();
        }
        let digest = Sha256::new()
            .chain_update(b"utalk/mcp/conversation/v1")
            .chain_update(self.id.as_bytes())
            .chain_update(self.scope_generation.to_le_bytes())
            .chain_update(key.as_bytes())
            .finalize();
        Some(Scope {
            key: key.into(),
            id: format!("{digest:x}")[..32].into(),
        })
    }

    pub(super) fn accepts(&self, scope: &Scope) -> bool {
        self.scope_for(&scope.key).as_ref() == Some(scope)
    }

    pub(super) fn resolve(&mut self, keys: impl IntoIterator<Item = String>) {
        debug_assert!(self.rights.all_conversations);
        let mut keys: Vec<_> = keys.into_iter().collect();
        keys.sort_unstable();
        keys.dedup();
        self.scopes = keys
            .into_iter()
            .filter_map(|key| self.scope_for(&key))
            .collect();
    }
}

impl Store {
    // This is a request-local snapshot. The normal send path still checks that
    // the recipient is online, unblocked and unchanged at final submission.
    pub(super) async fn write_scopes(
        &self,
        client: &mut Grant,
        req: &query::Request,
    ) -> Result<(), String> {
        if !client.rights.all_conversations {
            return Ok(());
        }
        let mut keys = Vec::new();
        match &*req.tool {
            "create_action" => {
                let id = req
                    .args
                    .get("reference")
                    .and_then(Value::as_str)
                    .and_then(|s| s.rsplit_once(':'))
                    .and_then(|(_, v)| v.parse::<i64>().ok())
                    .ok_or(BAD_QUERY)?;
                let key = self
                    .db
                    .mcp_message_thread(id)
                    .await
                    .map_err(|_| STORAGE)?
                    .ok_or(BAD_QUERY)?;
                if self
                    .directory(std::slice::from_ref(&key))
                    .await?
                    .contains_key(&key)
                {
                    keys.push(key);
                }
            }
            "send_message" if client.can_send_direct => {
                // Offline peers are also valid destinations. Submission checks
                // their saved identity and only auto-dispatches on an exact match.
                keys.extend(
                    self.all_directory()
                        .await?
                        .into_keys()
                        .filter(|k| !k.starts_with("room:")),
                );
            }
            "send_reply" | "send_attachment" | "list_group_members" | "send_group_message" => {
                if client.can_send_direct
                    && !matches!(
                        req.tool.as_str(),
                        "list_group_members" | "send_group_message"
                    )
                {
                    keys.extend(
                        self.live
                            .lock()
                            .unwrap()
                            .online
                            .keys()
                            .filter(|k| !k.starts_with("room:"))
                            .cloned(),
                    );
                }
                if client.rights.can_group || client.rights.can_members {
                    let book = self.db.book().await.map_err(|_| STORAGE)?;
                    keys.extend(
                        book.seats
                            .values()
                            .filter(|s| {
                                s.state == utalk_core::rooms::State::Active && s.room.joined(&s.me)
                            })
                            .map(|s| s.key()),
                    );
                }
            }
            _ => return Ok(()),
        }
        client.resolve(keys);
        Ok(())
    }
}

#[cfg(all(test, any(windows, target_os = "macos")))]
mod tests {
    use crate::mcp::tests::{call, config, expect_reply, pair, room, secret, seed};
    use crate::mcp::{Bridge, Rights};
    use serde_json::json;
    use std::collections::HashSet;
    use utalk_core::secure::Policy;
    use utalk_storage::History;

    fn quick() -> Rights {
        Rights {
            all_conversations: true,
            can_group: true,
            can_members: true,
            any_file: true,
            can_attach: true,
            ..Rights::default()
        }
    }

    #[tokio::test]
    async fn quick_grant_discovers_future_contacts_groups_and_writes_without_expanding_other_clients()
     {
        let dir = tempfile::tempdir().unwrap();
        let db = History::open(&dir.path().join("db")).await.unwrap();
        let b = Bridge::load(
            dir.path(),
            db.clone(),
            std::env::current_exe().unwrap(),
            || Some((0, Policy::default())),
        );
        b.toggle(true).await.unwrap();
        assert!(
            b.grant(None, "empty".into(), vec![], 7, false)
                .await
                .is_err()
        );
        assert!(
            b.authorize(None, "ambiguous".into(), vec!["a".into()], 7, true, quick())
                .await
                .is_err()
        );
        let grant = b
            .authorize(None, "quick".into(), vec![], 7, true, quick())
            .await
            .unwrap();
        let token = secret(&config(&grant));
        let client = b.status()["clients"][0].clone();
        assert_eq!(client["all_conversations"], true);
        assert_eq!(client["any_file"], true);
        assert_eq!(client["keys"], json!([]));
        assert_eq!(client["roots"], json!([]));
        assert_eq!(
            call(&b, &token, "list_contacts", json!({})).await.unwrap()["items"],
            json!([])
        );
        assert_eq!(
            call(&b, &token, "list_group_members", json!({}))
                .await
                .unwrap()["items"],
            json!([])
        );

        let old = seed(&b, 4041, "另一个人", "只有旧客户端选了我").await;
        let scoped = secret(&config(
            &b.grant(None, "limited".into(), vec![old.clone()], 7, false)
                .await
                .unwrap(),
        ));
        let (key, host, peer, mut events) = pair(&b).await;
        b.bind_handle(host.clone());
        let chat = call(
            &b,
            &token,
            "list_conversations",
            json!({"query":"本机测试员"}),
        )
        .await
        .unwrap();
        let entry = &chat["items"][0];
        let reference = entry["reference"].as_str().unwrap();
        assert_eq!(b.store.locate(reference).await.unwrap()["key"], key);
        let id = &entry["conversation_id"];
        assert_eq!(
            call(&b, &scoped, "list_contacts", json!({})).await.unwrap()["items"]
                .as_array()
                .unwrap()
                .len(),
            1
        );
        assert!(
            call(&b, &scoped, "get_messages", json!({"conversation_id":id}))
                .await
                .is_err()
        );
        let message = call(
            &b,
            &token,
            "send_reply",
            json!({"reference":reference,"text":"快捷消息"}),
        )
        .await
        .unwrap();
        expect_reply(&mut events, "快捷消息").await;
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(4);
        loop {
            if call(
                &b,
                &token,
                "get_send_status",
                json!({"send_id":message["send_id"]}),
            )
            .await
            .unwrap()["status"]
                == "delivered"
            {
                break;
            }
            assert!(std::time::Instant::now() < deadline);
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        let mut seat = room(&b).await;
        assert_eq!(
            call(&b, &token, "list_group_members", json!({}))
                .await
                .unwrap()["items"]
                .as_array()
                .unwrap()
                .len(),
            1
        );
        seat.room.members.retain(|m| m.id != seat.me);
        let n = utalk_storage::journal::Journal::new(db.clone(), None)
            .push(utalk_core::Event::Space(Box::new(
                utalk_core::rooms::Update::Roster(seat),
            )))
            .await
            .unwrap()
            .unwrap();
        b.observe(&n);
        assert_eq!(
            call(&b, &token, "list_group_members", json!({}))
                .await
                .unwrap()["items"],
            json!([])
        );
        assert_eq!(b.status()["clients"][0]["keys"], json!([]));
        b.grant(
            Some(client["id"].as_str().unwrap().into()),
            "quick".into(),
            vec![old],
            7,
            false,
        )
        .await
        .unwrap();
        assert!(
            call(&b, &token, "get_messages", json!({"conversation_id":id}))
                .await
                .is_err()
        );
        assert!(
            call(&b, &token, "list_attachment_roots", json!({}))
                .await
                .is_err()
        );
        assert!(b.store.locate(reference).await.is_err());
        host.stop().await.unwrap();
        peer.stop().await.unwrap();
        b.shutdown();
    }

    #[tokio::test]
    async fn dynamic_ids_survive_reopen_and_are_isolated_revocable_and_not_limited_to_128() {
        let dir = tempfile::tempdir().unwrap();
        let db = History::open(&dir.path().join("db")).await.unwrap();
        let open = || {
            Bridge::load(
                dir.path(),
                db.clone(),
                std::env::current_exe().unwrap(),
                || Some((0, Policy::default())),
            )
        };
        let b = open();
        b.toggle(true).await.unwrap();
        let mut tokens = vec![];
        for name in ["first", "second"] {
            let grant = b
                .authorize(
                    None,
                    name.into(),
                    vec![],
                    7,
                    false,
                    Rights {
                        all_conversations: true,
                        ..Default::default()
                    },
                )
                .await
                .unwrap();
            tokens.push(secret(&config(&grant)));
        }
        let t = &tokens[0];
        let key = seed(&b, 4231, "样本", "分组").await;
        for i in 0..135 {
            seed(&b, 5000 + i, "好友", "").await;
        }
        let mut ids = HashSet::new();
        let mut args = json!({"limit":50});
        loop {
            let page = call(&b, t, "list_contacts", args).await.unwrap();
            for row in page["items"].as_array().unwrap() {
                assert!(ids.insert(row["conversation_id"].to_string()));
            }
            if page["next_before"].is_null() {
                break;
            }
            args = json!({"before":page["next_before"],"limit":50});
        }
        assert_eq!(ids.len(), 136);
        let chat = call(&b, t, "list_conversations", json!({})).await.unwrap();
        let item = &chat["items"][0];
        let reference = item["reference"].as_str().unwrap();
        let args = json!({"conversation_id":item["conversation_id"]});
        assert!(
            call(&b, &tokens[1], "get_messages", args.clone())
                .await
                .is_err()
        );
        assert!(
            call(
                &b,
                t,
                "send_message",
                json!({"conversation_id":item["conversation_id"],"text":"read-only"})
            )
            .await
            .is_err()
        );
        b.shutdown();
        tokio::task::yield_now().await;
        let b = open();
        assert_eq!(b.store.locate(reference).await.unwrap()["key"], key);
        assert_eq!(
            call(&b, t, "get_messages", args.clone()).await.unwrap()["items"][0]["text"],
            "分组"
        );
        assert!(b.change_history(&[], db.restore(b"invalid")).await.is_err());
        assert!(call(&b, t, "get_messages", args.clone()).await.is_ok());
        b.change_history(&[key], async { Ok(()) }).await.unwrap();
        assert!(b.store.locate(reference).await.is_err());
        assert!(call(&b, t, "get_messages", args).await.is_err());
        assert!(call(&b, t, "list_conversations", json!({})).await.is_ok());
        b.change_history(&[], async { Ok(()) }).await.unwrap();
        assert!(b.status()["clients"].as_array().unwrap().is_empty());
        assert!(call(&b, t, "list_contacts", json!({})).await.is_err());
    }
}
