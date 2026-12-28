//! 本机授权文件的读取、旧版迁移与原子替换。
use super::{DOMAIN, Grant, Live, Registry, Store, UNAVAILABLE, query};
use crate::protection;
use rand_core::{OsRng, RngCore};
use serde_json::json;
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

impl Registry {
    /// 旧版只允许创建草稿。保留客户端凭据和会话别名，直发必须重新授权。
    fn migrate_draft_grants(&mut self) {
        for client in &mut self.grants {
            client.can_send_direct = false;
            let rights = &mut client.rights;
            rights.can_group = false;
            rights.can_attach = false;
            rights.any_file = false;
            rights.all_conversations = false;
            rights.roots.clear();
            rights.action_keyword = None;
            if let Some(tools) = &mut rights.tools {
                tools.retain(|tool| query::read_tool(tool));
            }
        }
        self.direct = true;
    }
}

#[test]
fn tool_defaults_and_legacy_grants_match_the_desktop_contract() {
    use super::{Rights, drafts};
    use std::collections::BTreeSet;
    let policy: std::collections::HashMap<String, Vec<String>> =
        serde_json::from_str(include_str!("../../../tests/fixtures/mcp-tools.json")).unwrap();
    let names: BTreeSet<_> = ["read", "sendHistory", "send", "localAction"]
        .into_iter()
        .flat_map(|kind| policy[kind].iter().map(String::as_str))
        .collect();
    let installed = query::TOOLS
        .into_iter()
        .chain([query::WAIT])
        .chain(drafts::TOOLS);
    assert_eq!(installed.clone().count(), names.len());
    assert_eq!(installed.collect::<BTreeSet<_>>(), names);
    let mut grant = Grant {
        id: "test".into(),
        name: "test".into(),
        days: 7,
        digest: [0; 32],
        scopes: vec![],
        scope_generation: 0,
        can_send_direct: true,
        rights: Rights {
            can_group: true,
            can_attach: true,
            any_file: true,
            all_conversations: true,
            ..Default::default()
        },
    };
    for &name in &names {
        assert!(query::known(name));
        assert_eq!(
            grant.allows(name),
            !policy["disabledByDefault"].iter().any(|t| t == name),
            "{name}"
        );
    }
    // Send-history queries are read-only in the bridge, but a migrated
    // draft-only whitelist cannot carry over access to new send records.
    grant.rights.tools = Some(names.iter().map(|s| s.to_string()).collect());
    let mut registry = Registry {
        grants: vec![grant],
        ..Default::default()
    };
    registry.migrate_draft_grants();
    let grant = &registry.grants[0];
    assert!(!grant.can_send_direct && !grant.rights.can_group && !grant.rights.can_attach);
    assert!(!grant.rights.any_file && !grant.rights.all_conversations);
    for name in names {
        assert_eq!(
            grant.allows(name),
            policy["read"].iter().any(|t| t == name),
            "{name}"
        );
    }
}

impl Store {
    fn read_registry(&self) -> std::io::Result<Registry> {
        let sealed = std::fs::read(&self.file)?;
        let bytes = protection::crypt(&sealed, DOMAIN, false)?;
        serde_json::from_slice(&bytes).map_err(std::io::Error::other)
    }

    pub(super) fn restore_registry(&self, live: &mut Live) {
        if !self.file.exists() {
            return;
        }
        let Ok(mut registry) = self.read_registry() else {
            live.warning = Some("本机授权无法解密，已关闭 MCP。重新启用会重置旧授权。".into());
            return;
        };
        if registry.direct {
            live.registry = registry;
            return;
        }
        // 即使无法保存迁移结果，本次也只能使用收紧后的权限。下次启动会重新迁移。
        registry.migrate_draft_grants();
        live.registry = registry.clone();
        if let Err(error) = self.persist(live, registry) {
            live.warning = Some(format!("{error}。旧授权已限制为只读。"));
        }
    }

    pub(super) fn failed(&self, live: &mut Live, reason: String) {
        let mut saved = live.registry.clone();
        saved.enabled = false;
        if self.persist(live, saved).is_err() {
            live.registry.enabled = false;
            live.drafts.clear();
            self.draft_signal.notify_one();
            live.version = live.version.wrapping_add(1);
            live.warning = Some(format!(
                "{reason}。本次已停用，但未能保存关闭状态，请检查本地存储。"
            ));
        } else {
            live.warning = Some(reason);
        }
    }

    pub(super) fn persist(&self, live: &mut Live, registry: Registry) -> Result<(), String> {
        let bytes = Zeroizing::new(serde_json::to_vec(&registry).map_err(|_| "无法保存授权")?);
        let sealed = protection::crypt(&bytes, DOMAIN, true).map_err(|_| "无法保护授权")?;
        protection::save(&self.file, &sealed, true).map_err(|_| "无法写入本机授权设置")?;
        live.version = live.version.wrapping_add(1);
        // 写入成功后才替换内存中的权限。被修改或重置的凭据不能继承待发请求。
        if live.invalidate_drafts(&registry) {
            self.draft_signal.notify_one();
        }
        live.feeds.clear();
        live.rules.clear();
        live.active_transfers.clear();
        live.registry = registry;
        live.warning = None;
        Ok(())
    }

    pub(super) fn issue_credentials(
        &self,
        endpoint: &str,
        client: &mut Grant,
    ) -> Result<String, String> {
        if !self.exe.is_file() {
            return Err(UNAVAILABLE.into());
        }
        // A client would keep launching a path that disappears with the disk image.
        if crate::settings::temporary_location(&self.exe) {
            return Err(crate::settings::MOVE_FIRST.into());
        }
        let mut random = Zeroizing::new([0u8; 32]);
        OsRng
            .try_fill_bytes(random.as_mut_slice())
            .map_err(|_| "无法生成凭据")?;
        let secret = Zeroizing::new(
            random
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect::<String>(),
        );
        client.digest = Sha256::digest(secret.as_bytes()).into();
        let key = format!("utalk-{}", &client.id[..8]);
        serde_json::to_string_pretty(&json!({
            "mcpServers": {
                (key): {
                    "command": self.exe,
                    "args": ["--endpoint", endpoint],
                    "env": { "UTALK_MCP_TOKEN": secret.as_str() }
                }
            }
        }))
        .map_err(|_| "无法生成配置".into())
    }
}
