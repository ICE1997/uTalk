//! Opt-in local keyword rule. Queue only references, then re-read visible text
//! under the original grant and lock epoch. There is no network send path here.
use super::{DENIED, Live, Rights, STORAGE, Scope, Store, query};
use serde_json::json;
use std::sync::Arc;

const REQUIRES: [&str; 3] = [query::WAIT, "get_new_messages", "create_action"];
pub(super) fn validate(r: &mut Rights) -> Result<(), String> {
    let Some(pattern) = r.action_keyword.take() else {
        return Ok(());
    };
    let pattern = pattern.trim();
    if pattern.is_empty() {
        return Ok(());
    }
    if pattern.chars().count() > 32
        || pattern.chars().any(char::is_control)
        || !r
            .tools
            .as_ref()
            .is_some_and(|tools| REQUIRES.iter().all(|name| tools.iter().any(|t| t == name)))
    {
        return Err("请为关键词规则授权事件订阅、增量查询和创建待办，并填写 1–32 字关键词".into());
    }
    r.action_keyword = Some(pattern.into());
    Ok(())
}

pub(super) struct Candidate {
    epoch: u64,
    version: u64,
    owner: String,
    scope: Scope,
    id: i64,
}

impl Live {
    pub(super) fn match_rule(
        &mut self,
        key: &str,
        message: &utalk_storage::Message,
        epoch: u64,
    ) -> bool {
        if message.status.is_some()
            || message.recalled
            || message.transfer.is_some()
            || message.text.trim().is_empty()
        {
            return false;
        }
        let mut queued = false;
        for g in &self.registry.grants {
            if self.rules.len() >= 32 {
                break;
            }
            if let Some(pattern) = &g.rights.action_keyword
                && g.active()
                && message.text.contains(pattern)
                && let Some(s) = g.scope_for(key)
                && REQUIRES.iter().all(|tool| g.allows(tool))
            {
                self.rules.push_back(Candidate {
                    epoch,
                    version: self.version,
                    owner: g.id.clone(),
                    scope: s,
                    id: message.id,
                });
                queued = true;
            }
        }
        queued
    }
}

impl Store {
    pub(super) async fn run_rules(self: &Arc<Self>) {
        let jobs = std::mem::take(&mut self.live.lock().unwrap().rules);
        for job in jobs {
            let _ = self.propose(job).await;
        }
    }

    async fn propose(self: &Arc<Self>, job: Candidate) -> Result<(), String> {
        let mut client = {
            let l = self.live.lock().unwrap();
            if l.version != job.version
                || !l.registry.enabled
                || (self.access)().map(|v| v.0) != Some(job.epoch)
            {
                return Err(DENIED.into());
            }
            l.registry
                .grants
                .iter()
                .find(|g| g.id == job.owner && g.active())
                .cloned()
                .ok_or(DENIED)?
        };
        if client.rights.all_conversations {
            if !client.accepts(&job.scope)
                || !self
                    .directory(std::slice::from_ref(&job.scope.key))
                    .await?
                    .contains_key(&job.scope.key)
            {
                return Err(DENIED.into());
            }
            client.scopes = vec![job.scope.clone()];
        }
        let m = self
            .db
            .get_message(&job.scope.key, job.id)
            .await
            .map_err(|_| STORAGE)?;
        let keyword = client.rights.action_keyword.as_ref().ok_or(DENIED)?;
        if m.status.is_some() || m.recalled || m.transfer.is_some() || !m.text.contains(keyword) {
            return Err(DENIED.into());
        }
        let title: String = m
            .text
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .chars()
            .take(200)
            .collect();
        let request = query::Request {
            token: String::new(),
            tool: "create_action".into(),
            args: json!({
                "reference":format!("utalk:{}:{}",job.scope.id,job.id),
                "request_id":format!("rule_{}_{}",job.scope.id,job.id),
                "text":title,
            }),
        };
        let created = self
            .send_command(&client, &request, job.epoch, job.version)
            .await?;
        if let Some(id) = created["send_id"].as_str() {
            self.live.lock().unwrap().note_rule(id);
        }
        Ok(())
    }
}
