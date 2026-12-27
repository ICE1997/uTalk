//! Local tasks go through a desktop-only command. No transport handle is used.
use super::*;

pub(super) fn validate_action(text: &str, due: Option<i64>) -> Result<(), String> {
    validate(text)?;
    if text.chars().count() > 200 || text.chars().any(char::is_control) {
        return Err("请使用 1–200 字的单行待办标题".into());
    }
    if due.is_some_and(|t| t <= now() || t > 253402300799999) {
        return Err("请设置未来的截止时间或清空时间".into());
    }
    Ok(())
}

impl Store {
    pub(super) async fn action_peer(&self, key: &str) -> Result<Peer, String> {
        if let Some(id) = key.strip_prefix("room:") {
            let book = self.db.book().await.map_err(|_| STORAGE)?;
            return book
                .seats
                .get(id)
                .filter(|s| s.state == utalk_core::rooms::State::Active && s.room.joined(&s.me))
                .map(|s| s.peer())
                .ok_or(DENIED.into());
        }
        let mut peers = self
            .db
            .mcp_peers(&[key.into()])
            .await
            .map_err(|_| STORAGE)?;
        self.live
            .lock()
            .unwrap()
            .online
            .get(key)
            .cloned()
            .or_else(|| peers.remove(key))
            .filter(|p| !p.changed)
            .ok_or(DENIED.into())
    }
}

impl Bridge {
    pub(in crate::mcp) async fn accept_action(
        &self,
        id: &str,
        text: String,
        due: Option<i64>,
    ) -> Result<(), String> {
        validate_action(&text, due)?;
        let _guard = self.changes.lock().await;
        let (proposal, epoch, days, version) = {
            let mut l = self.store.live.lock().unwrap();
            let (epoch, _) = (self.store.access)().ok_or(DENIED)?;
            l.prune();
            let d = l.find_draft(id)?.clone();
            if d.status != Status::Pending || !d.action {
                return Err(INVALID.into());
            }
            let grant = l
                .registry
                .grants
                .iter()
                .find(|g| {
                    g.id == d.owner
                        && g.active()
                        && g.allows("draft_action")
                        && g.scopes.contains(&d.scope)
                })
                .ok_or(DENIED)?;
            (d, epoch, grant.days, l.version)
        };
        let key = &proposal.scope.key;
        let source = proposal.source().ok_or(SOURCE)?;
        let peer = self.store.action_peer(key).await?;
        let quote = self.store.draft_quote(key, Some(source), days).await?;
        {
            let mut l = self.store.live.lock().unwrap();
            let (current, policy) = (self.store.access)().ok_or(DENIED)?;
            if epoch != current
                || l.version != version
                || !l.registry.enabled
                || policy.blocked(&peer)
                || policy.changed(&peer)
            {
                return Err(DENIED.into());
            }
            l.prune();
            let d = l.find_draft(id)?;
            if d.status != Status::Pending || !d.action || quote != d.quote {
                return Err(INVALID.into());
            }
            d.status = Status::Sending;
        }
        let result = self.store.db.add_action(key, source, &text, due).await;
        self.store.update(id, |d| {
            if result.is_ok() {
                d.status = Status::Accepted;
                d.due_at = due;
                d.text = text;
                d.record("已加入本机待办");
            } else {
                d.status = Status::Failed;
                d.record("未创建待办");
            }
        });
        result.map_err(|_| "未创建待办，请检查原消息是否有效或已有待办")?;
        self.action_changed(key);
        Ok(())
    }
}
