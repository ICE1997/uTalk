//! Validate the complete wire request before resolving any local attachment.
use super::{PERMISSION, action};
use crate::mcp::{BAD_QUERY, Grant, Scope, attachments::Attachment, query};
use serde::Deserialize;
use serde_json::Value;
use sha2::{Digest, Sha256};

pub(super) fn validate(text: &str) -> Result<(), String> {
    let invalid = |c: char| {
        c.is_control() && !matches!(c, '\r' | '\n' | '\t')
            || matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' | '\u{fffe}' | '\u{ffff}')
    };
    if text.trim().is_empty() || text.chars().count() > 2000 || text.chars().any(invalid) {
        return Err("请使用 1–2000 字纯文本，不可包含无效控制字符".into());
    }
    Ok(())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Proposal {
    conversation_id: Option<String>,
    reference: Option<String>,
    #[serde(default)]
    pub(super) text: String,
    pub(super) request_id: Option<String>,
    #[serde(default)]
    pub(super) mentions: Vec<String>,
    root_id: Option<String>,
    pub(super) path: Option<String>,
    kind: Option<String>,
    pub(super) due_at: Option<i64>,
}

impl Proposal {
    pub(super) fn parse(
        client: &Grant,
        req: &query::Request,
    ) -> Result<(Self, Scope, Option<i64>), String> {
        let p: Self = serde_json::from_value(req.args.clone()).map_err(|_| BAD_QUERY)?;
        p.validate_fields(client, req)?;
        let (id, source) = match (&*req.tool, &p.conversation_id, &p.reference) {
            ("send_message" | "send_group_message" | "send_attachment", Some(id), None) => {
                (id.as_str(), None)
            }
            ("send_reply" | "create_action", None, Some(r)) => {
                let (id, n) = r
                    .strip_prefix("utalk:")
                    .and_then(|s| s.split_once(':'))
                    .ok_or(BAD_QUERY)?;
                let n = n
                    .parse::<i64>()
                    .ok()
                    .filter(|i| *i > 0 && i.to_string() == n)
                    .ok_or(BAD_QUERY)?;
                (id, Some(n))
            }
            _ => return Err(BAD_QUERY.into()),
        };
        let scope = client
            .scopes
            .iter()
            .find(|s| s.id == id)
            .ok_or(BAD_QUERY)?
            .clone();
        if req.tool == "create_action" {
            return Ok((p, scope, source));
        }
        if scope.key.starts_with("room:") {
            if !client.rights.can_group || req.tool == "send_message" {
                return Err(PERMISSION.into());
            }
        } else if !client.can_send_direct
            || req.tool == "send_group_message"
            || req.args.get("mentions").is_some()
        {
            return Err(PERMISSION.into());
        }
        Ok((p, scope, source))
    }

    // Distinguish a missing field from an explicitly provided null for tools
    // whose arguments are mutually exclusive.
    fn validate_fields(&self, client: &Grant, req: &query::Request) -> Result<(), String> {
        let action = req.tool == "create_action";
        if action {
            if req.args.get("mentions").is_some() || !client.allows("create_action") {
                return Err(PERMISSION.into());
            }
            action::validate_action(&self.text, self.due_at)?;
        } else if req.args.get("due_at").is_some() {
            return Err(BAD_QUERY.into());
        }
        let attachment = req.tool == "send_attachment";
        if !attachment || !self.text.is_empty() {
            validate(&self.text)?;
        }
        if let Some(key) = &self.request_id
            && (key.is_empty()
                || key.len() > 64
                || !key
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_')))
        {
            return Err(BAD_QUERY.into());
        }
        if attachment {
            if !client.rights.can_attach
                || req.args.get("root_id").is_some_and(Value::is_null)
                || self.path.is_none()
                || !matches!(self.kind.as_deref(), Some("file" | "image"))
                || req.args.get("mentions").is_some()
            {
                return Err(PERMISSION.into());
            }
        } else if self.root_id.is_some() || self.path.is_some() || self.kind.is_some() {
            return Err(BAD_QUERY.into());
        }
        Ok(())
    }

    pub(super) async fn attachment(&self, client: &Grant) -> Result<Option<Attachment>, String> {
        let Some(path) = &self.path else {
            return Ok(None);
        };
        let root = match (&self.root_id, client.rights.any_file) {
            (None, true) => None,
            (Some(id), false) => Some(
                client
                    .rights
                    .roots
                    .iter()
                    .find(|r| r.id == *id)
                    .ok_or(PERMISSION)?,
            ),
            _ => return Err(PERMISSION.into()),
        };
        Attachment::inspect(root, path, self.kind.as_deref().ok_or(BAD_QUERY)?)
            .await
            .map(Some)
    }

    pub(super) fn digest(&self, file: Option<&Attachment>, action: bool) -> [u8; 32] {
        let mut h = Sha256::new();
        h.update(
            serde_json::to_vec(&(
                &self.text,
                &self.mentions,
                &self.root_id,
                &self.path,
                &self.kind,
                action,
                self.due_at,
            ))
            .unwrap(),
        );
        if let Some(f) = file {
            h.update(f.digest);
        }
        h.finalize().into()
    }
}
