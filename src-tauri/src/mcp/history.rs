//! 会话合并和还原备份会改变历史消息所属的身份，先落盘收紧权限再执行数据库操作。
use super::{Bridge, Registry};

impl Registry {
    fn invalidate_conversations(&mut self, keys: &[String]) {
        if keys.is_empty() {
            // 还原备份时，即使快捷授权中没有显式会话，也要撤销。
            self.grants.clear();
            return;
        }
        self.grants.retain_mut(|grant| {
            if grant.rights.all_conversations {
                grant.scope_generation = grant.scope_generation.wrapping_add(1);
                true
            } else {
                grant.scopes.retain(|scope| !keys.contains(&scope.key));
                !grant.scopes.is_empty()
            }
        });
    }
}

impl Bridge {
    /// 即使桥接服务已关闭，也要确保应用崩溃后不会把原授权套到新的会话身份上。
    pub async fn change_history<T>(
        &self,
        keys: &[String],
        operation: impl Future<Output = Result<T, utalk_storage::Error>>,
    ) -> Result<T, String> {
        let _guard = self.store.changes.lock().await;
        let previous = {
            let mut live = self.store.live.lock().unwrap();
            let mut registry = live.registry.clone();
            registry.invalidate_conversations(keys);
            if registry.grants != live.registry.grants {
                let previous = live.registry.clone();
                self.store.persist(&mut live, registry)?;
                Some((previous, live.version))
            } else {
                None
            }
        };
        let outcome = operation.await;
        if let Some((previous, revision)) = previous {
            let mut live = self.store.live.lock().unwrap();
            // 仅当授权版本未变时才回滚，避免恢复等待期间用户已撤销的权限。
            if outcome.is_err() && revision == live.version {
                self.store.persist(&mut live, previous)?;
            } else {
                for grant in previous.grants {
                    if !live
                        .registry
                        .grants
                        .iter()
                        .any(|current| current.id == grant.id)
                    {
                        live.forget(&grant.id);
                    }
                }
            }
        }
        outcome.map_err(|error| error.to_string())
    }
}
