//! Read and validate dependencies without holding Live. Recheck access after
//! every preparation, then register or reuse a send ID under the same lock.
use super::{
    Draft, Group, INVALID, PERMISSION, Progress, Status, Work, proposal::Proposal, recipient,
    stored,
};
use crate::{
    BAD_QUERY, DENIED, Grant, Live, Scope, Store, attachments::Attachment, identifier, now, query,
};
use serde_json::{Value, json};
use std::time::Instant;
use utalk_core::{Peer, Quote, secure::Policy};
use utalk_mcp_contract::args::{Arguments, RetrySend, SendStatus};

const MAX_PENDING_PER_CLIENT: usize = 8;
const MAX_PENDING_TOTAL: usize = 32;
pub(super) const HISTORY_PER_CLIENT: usize = 50;

enum Destination {
    Direct,
    Group(Group),
    Offline(Peer),
    Action(Peer),
}

struct Creation {
    proposal: Proposal,
    scope: Scope,
    quote: Option<Quote>,
    attachment: Option<Attachment>,
    destination: Destination,
}

impl Store {
    pub(super) async fn prepare(
        &self,
        client: &Grant,
        req: &query::Request,
        epoch: u64,
        version: u64,
    ) -> Result<Work, String> {
        if matches!(
            req.tool.as_str(),
            "list_attachment_roots" | "list_group_members"
        ) {
            return self.directory_tool(client, req).await.map(Work::Reply);
        }
        if !client.can_send_direct && !client.rights.can_group && !client.allows("create_action") {
            return Err(PERMISSION.into());
        }
        let creation = match req.tool.as_str() {
            "send_message" | "send_reply" | "send_group_message" | "send_attachment"
            | "create_action" => Some(self.resolve_creation(client, req, epoch, version).await?),
            _ => None,
        };
        // A request_id this run does not hold may belong to an earlier run.
        if let Some(c) = &creation
            && let Some(request) = c.proposal.request_id.as_deref()
            && !self
                .live
                .lock()
                .unwrap()
                .drafts
                .iter()
                .any(|d| d.owner == client.id && d.request.as_deref() == Some(request))
        {
            let action = req.tool == "create_action";
            let content = c.proposal.digest(c.attachment.as_ref(), action);
            let source = c.quote.as_ref().and_then(|q| q.local);
            let digest = stored::request_digest(&content, &c.scope.key, source);
            if let Some(reply) = self.stored_request(client, request, digest).await? {
                return Ok(Work::Reply(reply));
            }
        }
        let mut live = self.live.lock().unwrap();
        let policy = self.draft_policy(&live, epoch, version)?;
        if live.prune() {
            self.draft_signal.notify_one();
        }
        if !client.active() {
            return Err(DENIED.into());
        }
        let Some(creation) = creation else {
            return live.existing_send(client, req, &policy);
        };
        let work = creation.register(&mut live, &policy, client, &req.tool)?;
        if matches!(work, Work::Submit(_)) {
            self.draft_signal.notify_one();
        }
        Ok(work)
    }

    async fn resolve_creation(
        &self,
        client: &Grant,
        req: &query::Request,
        epoch: u64,
        version: u64,
    ) -> Result<Creation, String> {
        let (proposal, scope, source) = Proposal::parse(client, req)?;
        let offline = req.tool == "send_message"
            && !self.live.lock().unwrap().online.contains_key(&scope.key);
        let destination = if req.tool == "create_action" {
            Destination::Action(self.action_peer(&scope.key).await?)
        } else if offline {
            Destination::Offline(self.action_peer(&scope.key).await?)
        } else if scope.key.starts_with("room:") {
            Destination::Group(self.group(client, &scope, &proposal.mentions).await?)
        } else {
            let live = self.live.lock().unwrap();
            let policy = self.draft_policy(&live, epoch, version)?;
            let peer = recipient(&live, &policy, &scope)?;
            if proposal.path.is_some() && peer.native_chat && peer.native_file_port.is_none() {
                return Err("原生文件通道不可用".into());
            }
            Destination::Direct
        };
        let quote = self.draft_quote(&scope.key, source, client.days).await?;
        let attachment = proposal.attachment(client).await?;
        Ok(Creation {
            proposal,
            scope,
            quote,
            attachment,
            destination,
        })
    }
}

impl Creation {
    fn register(
        self,
        live: &mut Live,
        policy: &Policy,
        client: &Grant,
        tool: &str,
    ) -> Result<Work, String> {
        let Self {
            proposal: p,
            scope,
            quote,
            attachment,
            destination,
        } = self;
        let deferred = matches!(destination, Destination::Offline(_));
        let action = matches!(destination, Destination::Action(_));
        let (peer, group) = match destination {
            Destination::Action(peer) | Destination::Offline(peer) => {
                if policy.changed(&peer) || policy.blocked(&peer) {
                    return Err(DENIED.into());
                }
                (peer, None)
            }
            Destination::Group(group) => (group.seat.peer(), Some(group)),
            Destination::Direct => (recipient(live, policy, &scope)?.clone(), None),
        };
        let digest = p.digest(attachment.as_ref(), action);
        let same = |d: &Draft| d.scope.id == scope.id && d.quote == quote && d.digest == digest;
        if let Some(reply) = live.check_new_send(&client.id, p.request_id.as_deref(), same)? {
            return Ok(Work::Reply(reply));
        }
        let draft = Draft {
            id: identifier(),
            owner: client.id.clone(),
            client: client.name.clone(),
            scope,
            peer,
            text: p.text,
            action,
            due_at: p.due_at,
            group,
            attachment,
            progress: Progress::default(),
            actions: vec![json!({"at":now(),"action":"收到请求"})],
            attempt: 0,
            tool: tool.to_owned(),
            error: None,
            quote,
            request: p.request_id,
            digest,
            created: Instant::now(),
            deferred,
            created_at: now(),
            status: Status::Preparing,
        };
        let id = draft.id.clone();

        if live.drafts.iter().filter(|d| d.owner == client.id).count() >= HISTORY_PER_CLIENT {
            let pos = live
                .drafts
                .iter()
                .rposition(|d| d.owner == client.id && !d.active())
                .ok_or("请等待当前请求完成")?;
            live.drafts.remove(pos);
        }
        live.drafts.push_front(draft);
        Ok(Work::Submit(id))
    }
}

impl Live {
    /// Prefer an exact request ID match over a pending duplicate. Clients can
    /// safely poll a completed request even when capacity is exhausted.
    fn check_new_send(
        &self,
        owner: &str,
        request: Option<&str>,
        same: impl Fn(&Draft) -> bool,
    ) -> Result<Option<Value>, String> {
        let mut pending = 0;
        let mut mine = 0;
        let mut duplicate = false;
        for d in &self.drafts {
            let preparing = d.status == Status::Preparing;
            if preparing {
                pending += 1;
            }
            if d.owner != owner {
                continue;
            }
            let matches = same(d);
            if request.is_some() && request == d.request.as_deref() {
                return if matches {
                    Ok(Some(d.summary()))
                } else {
                    Err("request_id 已对应另一条请求".into())
                };
            }
            if matches && !d.timed_out() && request.is_none() {
                return Ok(Some(d.summary()));
            }
            if preparing {
                mine += 1;
                duplicate |= matches;
            }
        }
        if duplicate {
            return Err("已存在相同的发送请求，请使用原 request_id 查询".into());
        }
        if mine >= MAX_PENDING_PER_CLIENT || pending >= MAX_PENDING_TOTAL {
            return Err("并发提交过多，请稍后重试".into());
        }
        Ok(None)
    }

    fn existing_send(
        &mut self,
        client: &Grant,
        req: &query::Request,
        policy: &Policy,
    ) -> Result<Work, String> {
        let args = req.args.as_object().ok_or(BAD_QUERY)?;
        let permitted = |d: &Draft| {
            d.owner == client.id && !policy.changed(&d.peer) && !policy.blocked(&d.peer)
        };
        match &*req.tool {
            "list_sends" if args.is_empty() => {
                let items: Vec<_> = self
                    .drafts
                    .iter()
                    .filter(|d| permitted(d))
                    .map(|d| d.describe(false))
                    .collect();
                Ok(Work::Reply(json!({"items":items})))
            }

            "get_send_status" => {
                let status = SendStatus::parse(args).ok_or(BAD_QUERY)?;
                let id = status.send_id.as_str();
                let d = self.find_draft(id)?;
                if !permitted(d) {
                    return Err(INVALID.into());
                }
                Ok(Work::Reply(d.summary()))
            }
            "retry_send" => {
                let retry = RetrySend::parse(args).ok_or(BAD_QUERY)?;
                let id = retry.send_id.as_str();
                let members = retry.members.into_strings();
                let d = self.find_draft(id)?;
                if !permitted(d)
                    || !client.rights.can_group
                    || !client.rights.can_members
                    || !client.allows(&d.tool)
                    || d.group.is_none()
                    || d.action
                    || !(1..=128).contains(&members.len())
                    || d.progress.stale
                    || d.progress.busy
                    || d.attempt == 0
                {
                    return Err(INVALID.into());
                }
                Ok(Work::Retry(id.to_owned(), members))
            }
            _ => Err(BAD_QUERY.into()),
        }
    }
}
