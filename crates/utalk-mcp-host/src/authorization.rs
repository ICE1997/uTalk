//! 修改授权时只在临时副本上变更，保存成功后才对当前连接生效。
use super::{
    Bridge, DENIED, Grant, MISSING, Registry, Rights, Root, Scope, identifier, now, query, workflow,
};
use serde_json::{Value, json};
use std::{collections::HashSet, path::PathBuf};

/// A grant as the settings page submits it. Missing flags mean "not allowed".
/// The published field name `can_draft` means direct sending.
#[derive(Default)]
pub struct GrantSettings {
    pub id: Option<String>,
    pub name: String,
    pub keys: Vec<String>,
    pub days: u32,
    pub can_draft: Option<bool>,
    pub can_group: Option<bool>,
    pub can_members: Option<bool>,
    pub can_attach: Option<bool>,
    pub all_conversations: Option<bool>,
    pub any_file: Option<bool>,
    pub roots: Option<Vec<PathBuf>>,
    pub tools: Option<Vec<String>>,
    pub expires_at: Option<i64>,
    pub action_keyword: Option<String>,
}

/// 来自桌面设置的输入。生成凭据和分配别名都由本机完成。
pub(super) struct Authorization {
    pub id: Option<String>,
    pub name: String,
    pub keys: Vec<String>,
    pub days: u32,
    pub can_send_direct: bool,
    pub rights: Rights,
}

impl Authorization {
    fn validate(&mut self) -> Result<(), String> {
        self.name = self.name.trim().to_owned();
        let name = &self.name;
        let keys = &self.keys;
        let rights = &mut self.rights;
        if name.is_empty()
            || name.chars().count() > 32
            || name.chars().any(char::is_control)
            || !(1..=90).contains(&self.days)
            || keys.is_empty() != rights.all_conversations
            || keys.len() > 128
            || keys.iter().collect::<HashSet<_>>().len() != keys.len()
            || keys.iter().any(|k| k.is_empty() || k.len() > 2048)
        {
            return Err(
                "请设置 1–32 字的名称、1–90 天时间范围，并选择全部会话或 1–128 个不同的会话".into(),
            );
        }
        rights.validate_tools_and_expiry()?;
        self.validate_recipients()?;
        self.rights.validate_attachments(self.can_send_direct)
    }

    fn validate_recipients(&self) -> Result<(), String> {
        if self.rights.all_conversations {
            return Ok(());
        }
        let has_direct = self.keys.iter().any(|key| !key.starts_with("room:"));
        let has_group = self.keys.iter().any(|key| key.starts_with("room:"));
        if self.can_send_direct && !has_direct {
            return Err("单聊发送权限需要至少选择一个单聊会话".into());
        }
        if (self.rights.can_group || self.rights.can_members) && !has_group {
            return Err("请至少选择一个群聊".into());
        }
        Ok(())
    }

    fn apply(mut self, client: &mut Grant) {
        // 路径相同但目录已被替换时，旧目录的标识不能继续使用。
        for root in &mut self.rights.roots {
            if let Some(previous) =
                client.rights.roots.iter().find(|previous| {
                    previous.path == root.path && previous.identity == root.identity
                })
            {
                root.id.clone_from(&previous.id);
            }
        }
        // 快捷授权的会话标识包含版本号。切换授权方式后，同一会话也要重新分配标识。
        if client.rights.all_conversations != self.rights.all_conversations {
            client.scope_generation = client.scope_generation.wrapping_add(1);
        }
        client.scopes = self
            .keys
            .into_iter()
            .map(|key| {
                let id = client
                    .scopes
                    .iter()
                    .find(|scope| scope.key == key)
                    .map(|scope| scope.id.clone())
                    .unwrap_or_else(identifier);
                Scope { key, id }
            })
            .collect();
        client.name = self.name;
        client.days = self.days;
        client.can_send_direct = self.can_send_direct;
        client.rights = self.rights;
    }
}

impl Rights {
    fn validate_tools_and_expiry(&mut self) -> Result<(), String> {
        if self
            .expires_at
            .is_some_and(|t| t <= now() || t > 253_402_300_799_999)
        {
            return Err("授权到期时间必须在未来".into());
        }
        if let Some(tools) = &mut self.tools {
            tools.sort_unstable();
            if tools.is_empty()
                || tools.windows(2).any(|w| w[0] == w[1])
                || tools.iter().any(|t| !query::known(t))
            {
                return Err("请至少选择一个有效工具，且不可重复".into());
            }
        }
        workflow::validate(self)
    }

    fn validate_attachments(&mut self, can_send_direct: bool) -> Result<(), String> {
        if !self.can_attach {
            self.any_file = false;
            self.roots.clear();
            return Ok(());
        }
        if !(can_send_direct || self.can_group) {
            return Err("请先开启单聊或群聊发送权限".into());
        }
        if self.any_file {
            self.roots.clear();
        } else if !(1..=8).contains(&self.roots.len()) {
            return Err("请选择 1–8 个目录或允许直接指定本机文件".into());
        }
        Ok(())
    }
}

impl Registry {
    fn client_index(&self, id: &str) -> Result<usize, String> {
        self.grants
            .iter()
            .position(|grant| grant.id == id)
            .ok_or_else(|| MISSING.into())
    }

    fn take_client(&mut self, request: &Authorization) -> Result<Grant, String> {
        let name = request.name.to_lowercase();
        if self.grants.iter().any(|grant| {
            Some(&grant.id) != request.id.as_ref() && grant.name.to_lowercase() == name
        }) {
            return Err("已有同名连接".into());
        }
        if let Some(id) = &request.id {
            let index = self.client_index(id)?;
            return Ok(self.grants.remove(index));
        }
        if self.grants.len() >= 16 {
            return Err("最多允许 16 个客户端".into());
        }
        Ok(Grant {
            id: identifier(),
            name: String::new(),
            days: request.days,
            scopes: vec![],
            scope_generation: 0,
            can_send_direct: false,
            rights: Rights::default(),
            digest: [0; 32],
        })
    }
}

impl Bridge {
    /// Validate the settings, check attachment roots and save the grant.
    /// A new or reset grant returns its client configuration once.
    pub async fn save_settings(&self, settings: GrantSettings) -> Result<Value, String> {
        let GrantSettings {
            id,
            name,
            keys,
            days,
            can_draft,
            can_group,
            can_members,
            can_attach,
            all_conversations,
            any_file,
            roots,
            tools,
            expires_at,
            action_keyword,
        } = settings;
        let mut rights = Rights {
            action_keyword,
            tools,
            expires_at,
            can_group: can_group.unwrap_or(false),
            can_members: can_members.unwrap_or(false),
            can_attach: can_attach.unwrap_or(false),
            all_conversations: all_conversations.unwrap_or(false),
            any_file: any_file.unwrap_or(false),
            roots: vec![],
        };
        if rights.can_attach && !rights.any_file {
            let paths = roots.unwrap_or_default();
            if paths.len() > 8 {
                return Err("最多允许 8 个目录".into());
            }
            rights.roots = tokio::task::spawn_blocking(move || {
                let mut seen = HashSet::new();
                paths
                    .into_iter()
                    .map(|path| {
                        let root = Root::new(path)?;
                        if !seen.insert(root.path.to_string_lossy().to_lowercase()) {
                            return Err("目录重复".into());
                        }
                        Ok(root)
                    })
                    .collect::<Result<Vec<Root>, String>>()
            })
            .await
            .map_err(|_| "目录校验失败")??;
        }
        self.save_grant(Authorization {
            id,
            name,
            keys,
            days,
            can_send_direct: can_draft.unwrap_or(false),
            rights,
        })
        .await
    }

    pub(super) async fn save_grant(&self, mut request: Authorization) -> Result<Value, String> {
        // 变更锁覆盖目录查询，避免和历史合并交错。等待数据库时必须释放 live 锁。
        let _guard = self.store.changes.lock().await;
        request.validate()?;
        if !request.rights.all_conversations {
            let known = self.store.directory(&request.keys).await?;
            if request.keys.iter().any(|key| !known.contains_key(key)) {
                return Err("授权对象不可用、未加入群聊或身份有变，请刷新后选择".into());
            }
        }
        let mut live = self.store.live.lock().unwrap();
        if !live.registry.enabled || (self.store.access)().is_none() {
            return Err(DENIED.into());
        }
        let mut registry = live.registry.clone();
        let mut client = registry.take_client(&request)?;
        let is_new = request.id.is_none();
        request.apply(&mut client);
        let config = if is_new {
            Some(
                self.store
                    .issue_credentials(&registry.endpoint, &mut client)?,
            )
        } else {
            None
        };
        registry.grants.push(client);
        self.store.persist(&mut live, registry)?;
        Ok(json!({ "config": config }))
    }

    pub fn reset_credentials(&self, id: &str) -> Result<Value, String> {
        let mut live = self.store.live.lock().unwrap();
        let mut registry = live.registry.clone();
        let index = registry.client_index(id)?;
        if !registry.enabled {
            return Err(DENIED.into());
        }
        let config = self
            .store
            .issue_credentials(&registry.endpoint, &mut registry.grants[index])?;
        self.store.persist(&mut live, registry)?;
        live.forget(id);
        Ok(json!({ "config": config }))
    }

    pub fn revoke(&self, id: &str) -> Result<(), String> {
        let mut live = self.store.live.lock().unwrap();
        let mut registry = live.registry.clone();
        let index = registry.client_index(id)?;
        registry.grants.remove(index);
        self.store.persist(&mut live, registry)?;
        live.forget(id);
        Ok(())
    }
}

#[cfg(test)]
impl Bridge {
    pub(super) async fn grant(
        &self,
        id: Option<String>,
        name: String,
        keys: Vec<String>,
        days: u32,
        can_send_direct: bool,
    ) -> Result<Value, String> {
        self.authorize(id, name, keys, days, can_send_direct, Rights::default())
            .await
    }

    pub(super) async fn authorize(
        &self,
        id: Option<String>,
        name: String,
        keys: Vec<String>,
        days: u32,
        can_send_direct: bool,
        rights: Rights,
    ) -> Result<Value, String> {
        self.save_grant(Authorization {
            id,
            name,
            keys,
            days,
            can_send_direct,
            rights,
        })
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::{Authorization, Grant, Registry, Rights};
    use crate::{Live, Root};
    use serde_json::json;

    #[test]
    fn direct_send_round_trips_through_the_legacy_settings_field() {
        let saved = json!({
            "id": "client",
            "name": "本机",
            "days": 7,
            "scopes": [{ "key": "peer", "id": "alias" }],
            "can_draft": true,
            "digest": vec![0; 32]
        });
        let grant: Grant = serde_json::from_value(saved).unwrap();
        assert!(grant.can_send_direct);
        let stored = serde_json::to_value(&grant).unwrap();
        let status = grant.public_status(&Live::default());
        for value in [&stored, &status] {
            assert_eq!(value["can_draft"], true);
            assert!(value.get("can_send_direct").is_none());
        }
        assert!(status.get("digest").is_none());
        assert!(serde_json::from_value::<Grant>(stored).unwrap() == grant);
    }

    fn edit(root_id: &str, identity: u8) -> Authorization {
        Authorization {
            id: None,
            name: "  本机  ".into(),
            days: 7,
            keys: vec!["peer".into()],
            can_send_direct: true,
            rights: Rights {
                can_attach: true,
                roots: vec![Root {
                    id: root_id.into(),
                    identity: [identity; 32],
                    path: "example".into(),
                }],
                ..Rights::default()
            },
        }
    }

    #[test]
    fn editing_a_grant_preserves_aliases_only_for_unchanged_targets() {
        let mut request = edit("first", 1);
        request.validate().unwrap();
        let mut client = Registry::default().take_client(&request).unwrap();
        request.apply(&mut client);
        assert_eq!(client.name, "本机");
        let original = client.scopes[0].clone();

        edit("second", 1).apply(&mut client);
        assert!(client.accepts(&original));
        assert_eq!(client.rights.roots[0].id, "first");

        let mut replacement = edit("third", 2);
        replacement.keys = vec!["other".into()];
        replacement.apply(&mut client);
        assert!(!client.accepts(&original));
        assert_eq!(client.rights.roots[0].id, "third");
    }
}
