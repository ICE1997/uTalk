use super::{BAD_QUERY, DAY, DENIED, Grant, Log, MISSING, STORAGE, Store, drafts, now};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
    time::Duration,
};
use subtle::ConstantTimeEq;
use utalk_core::Peer;

use utalk_mcp_contract::tools as contract;
pub(super) use utalk_mcp_contract::tools::{ATTACHMENT, WAIT};
pub(super) const QUERY_TIMEOUT: Duration = Duration::from_secs(6);

/// A tool of the published contract.
pub(super) fn known(tool: &str) -> bool {
    contract::find(tool).is_some()
}
/// Read tools, the only ones a migrated legacy grant keeps.
pub(super) fn read_tool(tool: &str) -> bool {
    contract::read_tool(tool)
}
impl Grant {
    pub(super) fn active(&self) -> bool {
        self.rights.expires_at.is_none_or(|t| t > now())
    }
    pub(super) fn allows(&self, tool: &str) -> bool {
        self.rights.tools.as_ref().map_or(
            contract::find(tool).is_none_or(|d| d.default_enabled),
            |list| list.iter().any(|t| t == tool),
        )
    }
}
pub(super) struct Target {
    name: String,
    online: bool,
}
/// Whether a finished request's answer is replaced with DENIED. A lock or
/// revocation withholds everything. A scope change (`changed`) withholds
/// reads, but not a send that already went out: hiding it would invite the
/// client to send it again.
fn withheld(revoked: bool, changed: bool, submitted: bool) -> bool {
    revoked || (changed && !submitted)
}

#[test]
fn a_submitted_send_survives_a_scope_change_but_not_a_lock() {
    assert!(!withheld(false, true, true));
    assert!(withheld(false, true, false));
    assert!(withheld(true, false, true));
    assert!(!withheld(false, false, false));
}

fn label(nick: &str) -> String {
    let nick = nick.trim();
    if nick.is_empty()
        || nick.contains(['/', '\\'])
        || nick.parse::<std::net::IpAddr>().is_ok()
        || nick.parse::<std::net::SocketAddr>().is_ok()
    {
        return "联系人".into();
    }
    nick.chars().filter(|c| !c.is_control()).take(64).collect()
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Request {
    pub token: String,
    pub tool: String,
    pub args: Value,
}
impl Request {
    pub(super) fn timeout(&self) -> Duration {
        // Local files up to 1 GiB must be read in full before transmission.
        if matches!(self.tool.as_str(), ATTACHMENT | "retry_send") {
            Duration::from_secs(45)
        } else if matches!(self.tool.as_str(), WAIT | contract::WAIT_SEND) {
            Duration::from_secs(21)
        } else {
            QUERY_TIMEOUT
        }
    }
}
impl Drop for Request {
    fn drop(&mut self) {
        use zeroize::Zeroize;
        self.token.zeroize()
    }
}

fn contacts(
    grant: &Grant,
    directory: &HashMap<String, Target>,
    args: &Value,
) -> Result<Value, String> {
    let input = args.as_object().ok_or(BAD_QUERY)?;
    if input
        .keys()
        .any(|k| !matches!(k.as_str(), "limit" | "before" | "query"))
    {
        return Err(BAD_QUERY.into());
    }
    let limit = input
        .get("limit")
        .map_or(Some(20), Value::as_u64)
        .filter(|n| (1..=50).contains(n))
        .ok_or(BAD_QUERY)? as usize;
    let end = input
        .get("before")
        .map_or(Some(grant.scopes.len() + 1), |v| {
            v.as_str()?.parse::<usize>().ok()
        })
        .filter(|n| *n > 0 && *n <= grant.scopes.len() + 1)
        .ok_or(BAD_QUERY)?;
    let keyword = input
        .get("query")
        .map_or(Some(""), Value::as_str)
        .ok_or(BAD_QUERY)?
        .trim()
        .to_lowercase();
    if keyword.chars().count() > 256 || keyword.contains('\0') {
        return Err(BAD_QUERY.into());
    }
    let mut items = vec![];
    let mut last = 0;
    let mut next = None;
    for (i, s) in grant.scopes.iter().enumerate().rev() {
        if i + 1 >= end || s.key.starts_with("room:") {
            continue;
        }
        let Some(person) = directory.get(&s.key) else {
            continue;
        };
        if !person.name.to_lowercase().contains(&keyword) {
            continue;
        }
        if items.len() == limit {
            next = Some(last.to_string());
            break;
        }
        items.push(json!({"conversation_id":s.id,"name":person.name,"online":person.online}));
        last = i + 1;
    }
    Ok(json!({"items":items,"next_before":next}))
}

impl Store {
    pub(super) async fn directory(
        &self,
        keys: &[String],
    ) -> Result<HashMap<String, Target>, String> {
        let peers = self.db.mcp_peers(keys).await.map_err(|_| STORAGE)?;
        self.visible_targets_with_book(keys.iter().cloned().collect(), peers, false)
            .await
    }
    pub(super) async fn all_directory(&self) -> Result<HashMap<String, Target>, String> {
        let peers = self.db.mcp_all_peers().await.map_err(|_| STORAGE)?;
        let mut keys: HashSet<_> = peers.keys().cloned().collect();
        keys.extend(self.live.lock().unwrap().online.keys().cloned());
        self.visible_targets_with_book(keys, peers, true).await
    }
    async fn visible_targets_with_book(
        &self,
        keys: HashSet<String>,
        peers: HashMap<String, Peer>,
        all: bool,
    ) -> Result<HashMap<String, Target>, String> {
        let mut result = HashMap::new();
        if all || keys.iter().any(|k| k.starts_with("room:")) {
            let book = self.db.book().await.map_err(|_| STORAGE)?;
            for seat in book.seats.values() {
                let key = seat.key();
                if (all || keys.contains(&key))
                    && seat.state == utalk_core::rooms::State::Active
                    && seat.room.joined(&seat.me)
                {
                    result.insert(
                        key,
                        Target {
                            name: label(&seat.room.name),
                            online: false,
                        },
                    );
                }
            }
        }
        let (_, policy) = (self.access)().ok_or(DENIED)?;
        let live = self.live.lock().unwrap();
        for key in keys.into_iter().filter(|key| !key.starts_with("room:")) {
            let online = live.online.get(&key);
            if let Some(p) = online.or_else(|| peers.get(&key))
                && !p.changed
                && !policy.changed(p)
                && !policy.blocked(p)
            {
                result.insert(
                    key,
                    Target {
                        name: label(&p.nick),
                        online: online.is_some(),
                    },
                );
            }
        }
        Ok(result)
    }
    pub(super) fn authenticate(&self, token: &str) -> Result<(Grant, u64), String> {
        if token.len() != 64 {
            return Err(DENIED.into());
        }
        let hash: [u8; 32] = Sha256::digest(token.as_bytes()).into();
        let l = self.live.lock().unwrap();
        if !l.registry.enabled {
            return Err(DENIED.into());
        }
        let client = l
            .registry
            .grants
            .iter()
            .find(|g| bool::from(g.digest.ct_eq(&hash)) && g.active())
            .ok_or(DENIED)?;
        Ok((client.clone(), l.version))
    }
    pub(super) async fn query(&self, grant: &mut Grant, req: &Request) -> Result<Value, String> {
        let directory = if grant.rights.all_conversations {
            let all = self.all_directory().await?;
            grant.resolve(all.keys().cloned());
            all
        } else {
            let keys: Vec<_> = grant.scopes.iter().map(|s| s.key.clone()).collect();
            self.directory(&keys).await?
        };
        if req.tool == "list_contacts" {
            return contacts(grant, &directory, &req.args);
        }
        // Search only the name we actually return. A stored historical label
        // can contain a previous address or a nickname that is no longer in use.
        let mut args = req.args.clone();
        let mut filter = String::new();
        if req.tool == "list_conversations"
            && let Some(v) = args.as_object_mut().and_then(|m| m.remove("query"))
        {
            let q = v.as_str().ok_or(BAD_QUERY)?;
            if q.chars().count() > 256 || q.contains('\0') {
                return Err(BAD_QUERY.into());
            }
            filter = q.trim().to_lowercase();
        }
        let targets: Vec<_> = grant
            .scopes
            .iter()
            .filter_map(|s| {
                directory
                    .get(&s.key)
                    .filter(|p| filter.is_empty() || p.name.to_lowercase().contains(&filter))
                    .map(|p| (s, p))
            })
            .collect();
        let keys: Vec<_> = targets.iter().map(|(s, _)| s.key.clone()).collect();
        if let Some(id) = args.get_mut("conversation_id") {
            let i = targets
                .iter()
                .position(|(scope, _)| Some(scope.id.as_str()) == id.as_str())
                .ok_or(BAD_QUERY)?;
            *id = json!((i + 1).to_string());
        }
        if let Some(reference) = args.get_mut("reference") {
            let (scope, row) = reference
                .as_str()
                .and_then(|s| s.strip_prefix("utalk:"))
                .and_then(|s| s.split_once(':'))
                .ok_or(BAD_QUERY)?;
            let index = targets
                .iter()
                .position(|(s, _)| s.id == scope)
                .ok_or(BAD_QUERY)?;
            *reference = json!(format!("utalk:{}:{row}", index + 1));
        }
        let earliest = now() - i64::from(grant.days) * DAY;
        let mut data = self.db.mcp_query(&keys, &req.tool, &args, earliest).await?;
        for item in data["items"].as_array_mut().ok_or(STORAGE)? {
            let n = item["conversation_id"]
                .as_str()
                .and_then(|s| s.parse::<usize>().ok())
                .and_then(|n| n.checked_sub(1))
                .ok_or(STORAGE)?;
            let (scope, person) = targets.get(n).ok_or(STORAGE)?;
            let id = item["message_id"].as_str().ok_or(STORAGE)?;
            let reference = format!("utalk:{}:{id}", scope.id);
            if req.tool == "get_transfer_status" {
                self.current_transfer(&scope.key, id.parse().map_err(|_| STORAGE)?, item)
                    .await?;
            }
            if let Some(text) = item["text"].as_str()
                && utalk_domain::faces::contains(text)
            {
                item["text"] = json!(utalk_domain::faces::flatten(text));
            }
            item["reference"] = json!(reference);
            item["conversation_id"] = json!(scope.id);
            item["name"] = json!(person.name);
            item["group"] = json!(scope.key.starts_with("room:"));
        }
        Ok(data)
    }

    pub(super) async fn dispatch(self: &Arc<Self>, request: Request) -> Result<Value, String> {
        let (mut client, version) = self.authenticate(&request.token)?;
        let epoch = (self.access)().map(|(epoch, _)| epoch);
        let draft = drafts::TOOLS.contains(&request.tool.as_str());
        let valid = known(&request.tool);
        // The adapter checks the same contract. Never rely on it.
        let well_formed = contract::find(&request.tool)
            .zip(request.args.as_object())
            .is_some_and(|(tool, args)| tool.valid(args));
        let started = std::time::Instant::now();
        let answer = if epoch.is_none() {
            Err(DENIED.into())
        } else if valid && !client.allows(&request.tool) {
            Err("此工具未获授权".into())
        } else if valid && well_formed {
            // Keep submission in this future. A detached blocking hash can
            // finish after timeout, but its result can no longer start a send.
            tokio::time::timeout(request.timeout(), async {
                if request.tool == WAIT {
                    self.wait_for_events(&client, &request.args, epoch.ok_or(DENIED)?, version)
                        .await
                } else if draft {
                    self.write_scopes(&mut client, &request).await?;
                    self.send_command(&client, &request, epoch.ok_or(DENIED)?, version)
                        .await
                } else {
                    self.query(&mut client, &request).await
                }
            })
            .await
            .unwrap_or_else(|_| {
                Err(if request.tool == "retry_send" {
                    "重试请求超时，请先用 send_id 查询发送状态并核实接收情况"
                } else if draft {
                    "请求超时，请查询发送状态，重试时复用原 request_id"
                } else {
                    "查询超时，请缩小范围"
                }
                .into())
            })
        } else {
            Err(BAD_QUERY.into())
        };
        // A query may have crossed an automatic lock or permission change.
        let mut l = self.live.lock().unwrap();
        let revoked = !client.active()
            || !l.registry.enabled
            || epoch.is_none()
            || (self.access)().map(|(epoch, _)| epoch) != epoch;
        let submitted = drafts::SUBMITS.contains(&request.tool.as_str()) && answer.is_ok();
        let answer = if withheld(revoked, l.version != version, submitted) {
            Err(DENIED.into())
        } else {
            answer
        };
        let count = answer
            .as_ref()
            .ok()
            .and_then(|v| v["items"].as_array())
            .map_or(usize::from(draft && answer.is_ok()), Vec::len);
        let at = now();
        if version == l.version && l.registry.enabled {
            l.recent.insert(client.id, at);
        }
        l.logs.push_front(Log {
            at,
            name: client.name,
            tool: if valid {
                request.tool.clone()
            } else {
                "未知工具".into()
            },
            count,
            ok: answer.is_ok(),
            elapsed_ms: started.elapsed().as_millis() as u64,
            error: answer.as_ref().err().map(|err| match err.as_str() {
                DENIED => "授权已变化、过期或应用锁定",
                STORAGE => "读取本机记录失败",
                "此工具未获授权" => "工具未授权",
                e if e.contains("超时") => "请求超时",
                e if e.contains("文件") || e.contains("目录") => "文件或目录校验失败",
                _ => "参数或访问范围不符",
            }),
        });
        if let Some(entry) = l.logs.front() {
            // Never the arguments, content or raw error: only what was called
            // and how it went, so a client's report can be checked later.
            log::info!(
                "mcp {} {} {} {}ms{}",
                entry.name,
                entry.tool,
                if entry.ok { "ok" } else { "failed" },
                entry.elapsed_ms,
                match entry.error {
                    Some(e) => format!(" ({e})"),
                    None => format!(" ({} items)", entry.count),
                },
            );
        }
        l.logs.truncate(100);
        answer
    }

    // Resolution is desktop-only. A reference cannot be used as a bearer credential.
    pub(super) async fn locate(&self, reference: &str) -> Result<Value, String> {
        let (scope, id) = reference
            .trim()
            .strip_prefix("utalk:")
            .and_then(|s| s.split_once(':'))
            .ok_or("请粘贴完整的消息引用")?;
        let id = id
            .parse::<i64>()
            .ok()
            .filter(|id| *id > 0)
            .ok_or(BAD_QUERY)?;
        let key = self
            .db
            .mcp_message_thread(id)
            .await
            .map_err(|_| STORAGE)?
            .ok_or(MISSING)?;
        let (days, version) = {
            let l = self.live.lock().unwrap();
            if !l.registry.enabled {
                return Err(DENIED.into());
            }
            l.registry
                .grants
                .iter()
                .filter(|g| g.active())
                .find(|g| g.scope_for(&key).is_some_and(|s| s.id == scope))
                .map(|g| (g.days, l.version))
                .ok_or(MISSING)?
        };
        let msg = self
            .db
            .get_message(&key, id)
            .await
            .map_err(|_| "消息已删除或不可用")?;
        if msg.recalled
            || msg.at < now() - i64::from(days) * DAY
            || !self
                .directory(std::slice::from_ref(&key))
                .await?
                .contains_key(&key)
            || self.live.lock().unwrap().version != version
            || (self.access)().is_none()
        {
            return Err("授权已变化、消息已撤回或超出时间范围".into());
        }
        Ok(json!({"key":key,"id":id}))
    }
}
