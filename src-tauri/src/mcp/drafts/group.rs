//! Resolve group identities only inside the desktop. MCP member handles are scoped
//! to the grant and conversation; room IDs, addresses and device IDs never leave it.
use crate::mcp::{BAD_QUERY, Grant, STORAGE, Scope, Store, query};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{collections::HashSet, sync::Arc};
use utalk_core::rooms::{Member, Seat, State as Membership};

pub(super) const ROOM_CHANGED: &str = "群成员或群资料已变化，请核实后重新提交";
pub(super) const PERMISSION: &str = "未授权该操作，请在 uTalk 中检查会话和客户端权限";

#[derive(Clone)]
pub(super) struct Group {
    pub seat: Arc<Seat>,
    pub recipients: Vec<Target>,
    pub mentions: Vec<String>,
    pub visible: bool,
}
#[derive(Clone)]
pub(super) struct Target {
    pub id: String,
    pub alias: String,
    pub name: String,
}

fn token(client: &Grant, scope: &Scope, id: &str) -> String {
    let digest = Sha256::new()
        .chain_update(client.digest)
        .chain_update(scope.id.as_bytes())
        .chain_update(id.as_bytes())
        .finalize();
    format!("{:x}", digest)[..32].into()
}

fn active(seat: &Seat) -> bool {
    seat.state == Membership::Active
        && seat.room.joined(&seat.me)
        && seat.native.as_ref().is_none_or(|n| n.synced)
}

fn name(m: &Member) -> String {
    let n = m.nick.trim();
    if n.is_empty()
        || n.contains(['/', '\\'])
        || n.parse::<std::net::IpAddr>().is_ok()
        || n.parse::<std::net::SocketAddr>().is_ok()
    {
        return "群成员".into();
    }
    n.chars().filter(|c| !c.is_control()).take(64).collect()
}

impl Group {
    pub(super) fn matches(&self, seat: &Seat) -> bool {
        active(seat)
            && self.seat.me == seat.me
            && self.seat.room == seat.room
            && self.seat.native.is_some() == seat.native.is_some()
    }
    pub(super) fn mentions(&self) -> Vec<String> {
        self.mentions
            .iter()
            .filter_map(|id| {
                let member = self.seat.room.member(id)?;
                let duplicate = self
                    .seat
                    .room
                    .members
                    .iter()
                    .any(|m| m.joined && m.id != member.id && m.nick == member.nick);
                Some(if duplicate {
                    format!("{}·{}", member.nick, &id[id.len().saturating_sub(5)..])
                } else {
                    member.nick.clone()
                })
            })
            .collect()
    }
    pub(super) fn text(&self, body: &str) -> String {
        let mut text = String::new();
        for nick in self.mentions() {
            text.push('@');
            text.push_str(&nick);
            text.push(' ');
        }
        text.push_str(body);
        text
    }
}

impl Store {
    pub(super) async fn group(
        &self,
        client: &Grant,
        scope: &Scope,
        mentions: &[String],
    ) -> Result<Group, String> {
        let id = scope.key.strip_prefix("room:").ok_or(BAD_QUERY)?;
        if !client.rights.can_group || (!mentions.is_empty() && !client.rights.can_members) {
            return Err(PERMISSION.into());
        }
        let seat = self
            .db
            .book()
            .await
            .map_err(|_| STORAGE)?
            .seats
            .remove(id)
            .filter(active)
            .ok_or(ROOM_CHANGED)?;
        let recipients: Vec<_> = seat
            .room
            .members
            .iter()
            .filter(|m| m.joined && m.id != seat.me)
            .map(|m| Target {
                id: m.id.clone(),
                alias: token(client, scope, &m.id),
                name: name(m),
            })
            .collect();
        if recipients.is_empty() {
            return Err("没有已加入的收件人".into());
        }
        if mentions.len() > 16 || mentions.iter().collect::<HashSet<_>>().len() != mentions.len() {
            return Err(BAD_QUERY.into());
        }
        let mentions = mentions
            .iter()
            .map(|arg| {
                recipients
                    .iter()
                    .find(|m| m.alias == *arg)
                    .map(|m| m.id.clone())
                    .ok_or(BAD_QUERY)
            })
            .collect::<Result<_, _>>()?;
        Ok(Group {
            seat: Arc::new(seat),
            recipients,
            mentions,
            visible: client.rights.can_members,
        })
    }

    pub(super) async fn directory_tool(
        &self,
        client: &Grant,
        req: &query::Request,
    ) -> Result<Value, String> {
        let args = req.args.as_object().ok_or(BAD_QUERY)?;
        let rights = &client.rights;
        if req.tool == "list_attachment_roots" {
            if !rights.can_attach || !args.is_empty() {
                return Err(PERMISSION.into());
            }
            let items = rights
                .roots
                .iter()
                .map(|r| json!({"root_id":r.id,"name":r.name()}))
                .collect::<Vec<_>>();
            return Ok(json!({"any_file":rights.any_file,"items":items}));
        }
        if !rights.can_members && !rights.can_group {
            return Err(PERMISSION.into());
        }
        let book = self.db.book().await.map_err(|_| STORAGE)?;
        let mut items = vec![];
        for s in &client.scopes {
            let Some(seat) = s
                .key
                .strip_prefix("room:")
                .and_then(|id| book.seats.get(id))
                .filter(|s| active(s))
            else {
                continue;
            };
            if args.is_empty() {
                items.push(json!({"conversation_id":s.id,"name":seat.room.name,"group":true}));
            } else if args.len() == 1
                && args.get("conversation_id").and_then(Value::as_str) == Some(s.id.as_str())
                && rights.can_members
            {
                for m in seat
                    .room
                    .members
                    .iter()
                    .filter(|m| m.joined && m.id != seat.me)
                {
                    items.push(json!({"member_id":token(client,s,&m.id),"name":name(m)}));
                }
                return Ok(json!({"items":items}));
            }
        }
        if !args.is_empty() {
            return Err(PERMISSION.into());
        }
        Ok(json!({"items":items}))
    }
}
