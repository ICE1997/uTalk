//! Per-grant change cursors. The journal is the source of truth, so a slow or
//! disconnected consumer needs a bounded set of dirty flags, not a message queue.
use super::{BAD_QUERY, Bridge, DENIED, Grant, Live, Store, identifier};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::HashMap;
use tokio::{
    sync::watch,
    time::{Duration, Instant},
};
use utalk_storage::journal::Notice;
const KINDS: [&str; 4] = ["messages", "revisions", "transfers", "actions"];

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Wait {
    after: Option<String>,
    timeout_ms: Option<u64>,
}

pub(super) struct Feed {
    nonce: String,
    sequence: u64,
    dirty: HashMap<String, [u64; 4]>,
    signal: watch::Sender<()>,
}

impl Default for Feed {
    fn default() -> Self {
        Self {
            nonce: identifier(),
            sequence: 0,
            dirty: HashMap::new(),
            signal: watch::channel(()).0,
        }
    }
}

impl Live {
    pub(super) fn publish(&mut self, n: &Notice) {
        match n {
            Notice::Message { key, message } if !message.recalled => {
                self.changed(key, 0);
                if message.transfer.is_some() {
                    self.changed(key, 2);
                }
            }
            Notice::Revised { key, message } => {
                self.changed(key, 1);
                if message.transfer.is_some() {
                    self.changed(key, 2);
                }
            }
            Notice::Revisions { key, .. } => self.changed(key, 1),
            Notice::Transfer { key, item } if item.stage != utalk_core::Stage::Transferring => {
                self.changed(key, 2)
            }
            _ => {}
        }
    }
    pub(super) fn changed(&mut self, key: &str, kind: usize) {
        if self.feeds.is_empty() || !self.registry.enabled {
            return;
        }
        for grant in &self.registry.grants {
            let Some(feed) = self.feeds.get_mut(&grant.id) else {
                continue;
            };
            if !grant.active() || !grant.includes(key) {
                continue;
            }
            if kind == 3 && !grant.allows("list_pending_actions") {
                continue;
            }
            feed.sequence += 1;
            feed.dirty.entry(key.to_owned()).or_default()[kind] = feed.sequence;
            feed.signal.send_replace(());
        }
    }
}

impl Bridge {
    pub(crate) fn action_changed(&self, key: &str) {
        self.store.live.lock().unwrap().changed(key, 3);
    }
}

impl Store {
    pub(super) async fn wait_for_events(
        &self,
        client: &Grant,
        args: &Value,
        epoch: u64,
        version: u64,
    ) -> Result<Value, String> {
        let params: Wait = serde_json::from_value(args.clone()).map_err(|_| BAD_QUERY)?;
        let delay = params.timeout_ms.unwrap_or(10000);
        if !(100..=20000).contains(&delay) {
            return Err(BAD_QUERY.into());
        }
        let end = Instant::now() + Duration::from_millis(delay);
        let (mut rx, mut after, nonce) = {
            let mut l = self.live.lock().unwrap();
            if l.version != version || !l.registry.enabled || !client.active() {
                return Err(DENIED.into());
            }
            let f = l.feeds.entry(client.id.clone()).or_default();
            let after = if let Some(cursor) = params.after {
                if cursor.len() > 128 {
                    return Err(BAD_QUERY.into());
                }
                let (token, s) = cursor.split_once('.').ok_or(BAD_QUERY)?;
                let seq = s.parse::<u64>().map_err(|_| BAD_QUERY)?;
                if token != f.nonce || seq > f.sequence {
                    return Ok(
                        json!({"events":[],"cursor":format!("{}.{}",f.nonce,f.sequence),"reset":true,"timed_out":false}),
                    );
                }
                seq
            } else {
                f.sequence
            };
            (f.signal.subscribe(), after, f.nonce.clone())
        };
        loop {
            if !client.active() || (self.access)().map(|a| a.0) != Some(epoch) {
                return Err(DENIED.into());
            }
            let (next, changed) = {
                let l = self.live.lock().unwrap();
                if l.version != version || !l.registry.enabled {
                    return Err(DENIED.into());
                }
                let f = l.feeds.get(&client.id).ok_or(DENIED)?;
                rx.borrow_and_update();
                let dirty = f
                    .dirty
                    .iter()
                    .filter(|(_, ticks)| ticks.iter().any(|t| *t > after))
                    .map(|(key, ticks)| (key.clone(), *ticks))
                    .collect::<Vec<_>>();
                (f.sequence, dirty)
            };
            let mut events = Vec::new();
            if !changed.is_empty() {
                let keys = changed
                    .iter()
                    .map(|(key, _)| key.clone())
                    .collect::<Vec<_>>();
                let visible = self.directory(&keys).await?;
                for (i, name) in KINDS.iter().enumerate() {
                    if changed
                        .iter()
                        .any(|(key, ticks)| ticks[i] > after && visible.contains_key(key))
                    {
                        events.push(*name);
                    }
                }
            }
            after = next;
            if !events.is_empty() || Instant::now() >= end {
                return Ok(
                    json!({"cursor":format!("{nonce}.{after}"),"events":events,"timed_out":events.is_empty(),"reset":false}),
                );
            }
            // Recheck the lock and TTL while idle. Do not keep the database open.
            let until = end.min(Instant::now() + Duration::from_secs(1));
            if let Ok(Err(_)) = tokio::time::timeout_at(until, rx.changed()).await {
                return Err(DENIED.into());
            }
        }
    }
}
#[cfg(all(test, any(windows, target_os = "macos")))]
mod tests {
    use super::*;
    use crate::mcp::Rights;
    use utalk_core::secure::Policy;
    use utalk_storage::History;
    #[tokio::test]
    async fn bursts_are_bounded_by_scope_count_not_event_count() {
        let dir = tempfile::tempdir().unwrap();
        let db = History::open(&dir.path().join("history")).await.unwrap();
        let b = Bridge::load(dir.path(), db, std::env::current_exe().unwrap(), || {
            Some((0, Policy::default()))
        });
        let key = super::super::tests::seed(&b, 4049, "订阅测试", "本机测试").await;
        b.toggle(true).await.unwrap();
        let rights = Rights {
            tools: Some(vec!["wait_for_events".into()]),
            ..Default::default()
        };
        let g = b
            .authorize(None, "订阅测试".into(), vec![key.clone()], 7, false, rights)
            .await
            .unwrap();
        let t = super::super::tests::secret(&super::super::tests::config(&g));
        let wait = |args| super::super::tests::call(&b, &t, "wait_for_events", args);
        let first = wait(json!({"timeout_ms":100})).await.unwrap();
        {
            let mut live = b.store.live.lock().unwrap();
            for i in 0..50_000 {
                live.changed(&key, i % 3);
                live.changed("irrelevant", 1);
            }
            let feed = live.feeds.values().next().unwrap();
            assert_eq!(feed.sequence, 50_000);
            assert_eq!(feed.dirty.len(), 1);
        }
        let result = wait(json!({"after":first["cursor"],"timeout_ms":100}))
            .await
            .unwrap();
        assert_eq!(
            result["events"],
            json!(["messages", "revisions", "transfers"])
        );
        assert!(result.to_string().len() < 200);
        b.toggle(false).await.unwrap();
        assert!(b.store.live.lock().unwrap().feeds.is_empty());
        b.store.db.close().await;
    }
}
