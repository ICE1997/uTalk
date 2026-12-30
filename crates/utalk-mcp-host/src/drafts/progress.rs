//! A delivery is keyed by the post/document ID (or the transfer UUID). Never
//! infer a recipient or a receipt from a filename, a timestamp or text.
use super::{Group, INVALID, Status, group};
use crate::identifier;
use serde_json::{Value, json};
use std::collections::HashSet;
use utalk_service::group_jobs::Recipient;
use utalk_storage::journal::Notice;

#[derive(Clone)]
struct Leg {
    post: String,
    state: String,
    uid: Option<String>,
    recalled: bool,
}
impl Leg {
    fn new(post: &str) -> Self {
        Self {
            post: post.into(),
            state: "pending".into(),
            uid: None,
            recalled: false,
        }
    }
    fn retryable(&self) -> bool {
        matches!(self.state.as_str(), "failed" | "offline" | "interrupted")
    }
    fn waiting(&self) -> bool {
        matches!(
            self.state.as_str(),
            "pending" | "queued" | "waiting" | "transferring"
        )
    }
    fn ok(&self) -> bool {
        matches!(self.state.as_str(), "delivered" | "sent")
    }
}
#[derive(Clone)]
struct Row {
    member: group::Target,
    body: Option<Leg>,
    file: Option<Leg>,
}
impl Row {
    fn legs(&self) -> impl Iterator<Item = &Leg> {
        self.body.iter().chain(self.file.iter())
    }
    fn legs_mut(&mut self) -> impl Iterator<Item = &mut Leg> {
        self.body.iter_mut().chain(self.file.iter_mut())
    }
    fn retryable(&self) -> bool {
        self.legs().any(Leg::retryable) && !self.legs().any(Leg::waiting)
    }
    fn status(&self) -> &str {
        self.legs()
            .find(|s| s.waiting())
            .or_else(|| self.legs().find(|s| !s.ok()))
            .or_else(|| self.legs().find(|s| s.state == "sent"))
            .map_or("delivered", |s| s.state.as_str())
    }
}
#[derive(Default, Clone)]
pub(super) struct Progress {
    rows: Vec<Row>,
    pub card: Option<String>,
    pub stale: bool,
    pub busy: bool,
    /// The first message row of an own group file post, seen in a notice.
    pub file_row: Option<i64>,
}
pub(super) struct Batch {
    pub body_id: String,
    pub file_id: String,
    pub texts: Vec<String>,
    pub files: Vec<String>,
    pub retries: Vec<Recipient>,
}
impl Progress {
    /// The transfer UUID of a direct attachment.
    pub(super) fn direct_file(&self) -> Option<&str> {
        self.rows.first()?.file.as_ref().map(|f| f.post.as_str())
    }
    pub(super) fn visible(&self, desktop: bool) -> Vec<Value> {
        self.rows.iter().map(|r| if desktop {
            json!({"id":r.member.alias,"name":r.member.name,"status":r.status(),"retryable":!self.busy&&!self.stale&&r.retryable()})
        } else {
            json!({"member_id":r.member.alias,"name":r.member.name,"status":r.status()})
        }).collect()
    }
    pub(super) fn needs_file(&self, selection: Option<&[String]>) -> bool {
        selection.is_none_or(|ids| {
            self.rows.iter().any(|r| {
                ids.contains(&r.member.alias) && r.file.as_ref().is_some_and(Leg::retryable)
            })
        })
    }
    pub(super) fn interrupt(&mut self) -> bool {
        let mut changed = false;
        for leg in self
            .rows
            .iter_mut()
            .flat_map(Row::legs_mut)
            .filter(|leg| leg.waiting())
        {
            leg.state = "interrupted".into();
            changed = true;
        }
        changed
    }
    pub(super) fn begin(
        &mut self,
        group: Option<&Group>,
        body: bool,
        file: bool,
        selection: Option<&[String]>,
    ) -> Result<Batch, String> {
        let mut batch = Batch {
            body_id: identifier(),
            file_id: identifier(),
            texts: vec![],
            files: vec![],
            retries: vec![],
        };
        if self.stale || self.busy {
            return Err(INVALID.into());
        }
        if let Some(ids) = selection {
            if group.is_none()
                || ids.is_empty()
                || ids.iter().collect::<HashSet<_>>().len() != ids.len()
                || !ids.iter().all(|id| {
                    self.rows
                        .iter()
                        .any(|r| r.member.alias == *id && r.retryable())
                })
            {
                return Err("只可重试已失败、离线或中断的原接收人".into());
            }
            if self.card.is_some()
                && self.rows.iter().any(|r| {
                    ids.contains(&r.member.alias)
                        && r.file
                            .as_ref()
                            .is_some_and(|s| s.retryable() && s.uid.is_none())
                })
            {
                return Err(INVALID.into());
            }
            for r in &mut self.rows {
                if !ids.contains(&r.member.alias) {
                    continue;
                }
                if let Some(step) = r.body.as_mut().filter(|s| s.retryable()) {
                    *step = Leg::new(&batch.body_id);
                    batch.texts.push(r.member.id.clone());
                }
                if let Some(step) = r.file.as_mut().filter(|s| s.retryable()) {
                    if let Some(uid) = step.uid.as_ref().filter(|_| self.card.is_some()) {
                        batch.retries.push(Recipient {
                            uid: uid.clone(),
                            member: r.member.id.clone(),
                        });
                        step.state = "pending".into();
                    } else {
                        *step = Leg::new(&batch.file_id);
                    }
                    batch.files.push(r.member.id.clone());
                }
            }
        } else {
            let recipients = group.map(|g| g.recipients.clone()).unwrap_or_else(|| {
                vec![group::Target {
                    id: String::new(),
                    alias: String::new(),
                    name: String::new(),
                }]
            });
            for member in recipients {
                if body {
                    batch.texts.push(member.id.clone());
                }
                if file {
                    batch.files.push(member.id.clone());
                }
                self.rows.push(Row {
                    member,
                    body: body.then(|| Leg::new(&batch.body_id)),
                    file: file.then(|| Leg::new(&batch.file_id)),
                });
            }
        }
        if group.is_none() {
            let uuid = uuid::Uuid::parse_str(&batch.file_id).map_err(|_| INVALID)?;
            batch.file_id = uuid.to_string();
            if let Some(f) = &mut self.rows[0].file {
                f.post.clone_from(&batch.file_id);
            }
        }
        self.busy = true;
        Ok(batch)
    }
    pub(super) fn merge_inline(&mut self, b: &mut Batch) {
        if b.texts.is_empty() || b.texts != b.files {
            return;
        }
        for r in &mut self.rows {
            if let Some(f) = r.file.as_mut().filter(|f| f.post == b.file_id) {
                f.post.clone_from(&b.body_id);
            }
        }
        b.file_id.clone_from(&b.body_id);
    }
    pub(super) fn status(&self) -> Status {
        let steps = || self.rows.iter().flat_map(Row::legs);
        if self.busy {
            Status::Sending
        } else if steps().any(Leg::waiting) {
            Status::Sent
        } else if steps().all(|s| s.recalled) {
            Status::Cancelled
        } else if steps().all(|s| s.state == "delivered") {
            Status::Delivered
        } else if steps().all(Leg::ok) {
            Status::Sent
        } else if steps().any(Leg::ok) {
            Status::Partial
        } else {
            Status::Failed
        }
    }
    pub(super) fn active(&self) -> bool {
        self.busy || self.rows.iter().any(|r| r.legs().any(Leg::waiting))
    }
    pub(super) fn complete(&mut self, post: &str, success: bool) {
        for r in &mut self.rows {
            for leg in r.legs_mut() {
                if leg.post == post && leg.waiting() {
                    leg.state = if success { "delivered" } else { "failed" }.into();
                }
            }
        }
    }
    pub(super) fn retry_failed(&mut self, uid: &str, state: &str) {
        for r in &mut self.rows {
            if let Some(leg) = r
                .file
                .as_mut()
                .filter(|leg| leg.uid.as_deref() == Some(uid) && leg.waiting())
            {
                leg.state = state.into();
            }
        }
    }
    pub(super) fn observe(&mut self, n: &Notice, key: &str, group_author: Option<&str>) -> bool {
        if self.rows.is_empty() {
            return false;
        }
        let Some(author) = group_author else {
            if let Notice::Transfer { item, .. } = n
                && item.outgoing
                && let Some(step) = self.rows[0].file.as_mut()
                && step.post == item.uid
            {
                use utalk_core::Stage;
                let state = match item.stage {
                    Stage::Completed => "delivered",
                    _ if item.image_sent_without_download() => "sent",
                    Stage::Cancelled => "cancelled",
                    Stage::Rejected => "rejected",
                    Stage::Expired | Stage::Failed => "failed",
                    _ => return false,
                };
                step.state = state.into();
                return true;
            }
            return false;
        };
        let messages = match n {
            Notice::Message { key: k, message } | Notice::Revised { key: k, message }
                if k == key =>
            {
                std::slice::from_ref(message)
            }
            Notice::Revisions { key: k, messages } if k == key => messages.as_slice(),
            _ => return false,
        };
        let mut changed = false;
        for message in messages {
            changed |= self.group_message(message, author);
        }
        changed
    }

    fn group_message(&mut self, msg: &utalk_storage::Message, author: &str) -> bool {
        let Some(details) = msg.details.as_ref() else {
            return false;
        };
        if details.author.id != author {
            return false;
        }
        let belongs =
            |leg: &Leg| details.id == leg.post || details.document.as_ref() == Some(&leg.post);
        let mut changed = false;
        // Redaction has already removed the attachment row. Match both legs by
        // their original identifiers, including a Classic multi-row document.
        if msg.recalled {
            for leg in self.rows.iter_mut().flat_map(Row::legs_mut) {
                if !leg.recalled && belongs(leg) {
                    leg.recalled = true;
                    leg.state = "cancelled".into();
                    changed = true;
                }
            }
            self.stale |= changed;
            return changed;
        }
        for row in &mut self.rows {
            let Some(step) = (if msg.transfer.is_some() {
                &mut row.file
            } else {
                &mut row.body
            }) else {
                continue;
            };
            // A late progress notification must not revive a withdrawn part.
            if step.recalled || !belongs(step) {
                continue;
            }
            if let Some(delivery) = details
                .deliveries
                .iter()
                .find(|d| d.member.id == row.member.id)
            {
                if msg.transfer.is_some() && self.file_row.is_none() {
                    self.file_row = Some(msg.id);
                }
                if let Some(file) = &msg.transfer
                    && file.group_share.as_ref().is_some_and(|link| link.durable)
                {
                    self.card = Some(file.uid.clone());
                }
                step.uid.clone_from(&delivery.uid);
                step.state.clone_from(&delivery.status);
                changed = true;
            }
        }
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use utalk_core::rooms::{Delivery, Details, Member};
    use utalk_storage::Message;

    const KEY: &str = "room:nwt:test";
    fn member(id: &str) -> Member {
        Member {
            id: id.into(),
            nick: id.into(),
            joined: true,
        }
    }
    fn withdrawn(id: &str, document: Option<&str>) -> Message {
        Message {
            device: None,
            document_id: None,
            details: Some(Box::new(Details {
                document: document.map(str::to_owned),
                id: id.into(),
                author: member("me"),
                mentions: vec![],
                reply: None,
                deliveries: vec![Delivery {
                    individual: false,
                    summary: None,
                    member: member("peer"),
                    status: "offline".into(),
                    uid: None,
                    route: None,
                }],
            })),
            recalled: true,
            id: 1,
            packet: "1".into(),
            text: "消息已撤回".into(),
            original_text: None,
            starred: false,
            quote: None,
            at: 1,
            status: Some("sent".into()),
            transfer: None,
        }
    }
    fn progress(body: Option<&str>) -> Progress {
        let mut p = Progress::default();
        for id in ["peer", "other"] {
            p.rows.push(Row {
                member: group::Target {
                    id: id.into(),
                    alias: id.into(),
                    name: id.into(),
                },
                body: body.map(Leg::new),
                file: Some(Leg::new("attachment")),
            });
        }
        for step in p.rows[0].legs_mut() {
            step.state = "offline".into();
        }
        assert!(p.rows[0].retryable());
        assert!(p.active());
        p
    }

    #[test]
    fn redacted_file_without_transfer_metadata_disables_retries() {
        let mut p = progress(None);
        let notice = Notice::Revised {
            key: KEY.into(),
            message: withdrawn("attachment", None),
        };
        assert!(!p.observe(&notice, "room:other", Some("me")));
        assert!(!p.observe(&notice, KEY, Some("other")));
        assert!(!p.stale);
        assert!(p.observe(&notice, KEY, Some("me")));
        assert!(p.stale);
        assert!(!p.active());
        assert_eq!(p.status(), Status::Cancelled);
        assert!(p.visible(true).iter().all(|row| row["retryable"] == false));
        assert!(!p.observe(&notice, KEY, Some("me")));
    }

    #[test]
    fn multi_row_recall_cancels_both_legs_and_ignores_late_updates() {
        let mut p = progress(Some("attachment"));
        let mut text = withdrawn("text-row", Some("attachment"));
        let notice = Notice::Revisions {
            key: KEY.into(),
            messages: vec![
                withdrawn("unrelated", None),
                text.clone(),
                withdrawn("image-row", Some("attachment")),
            ],
        };
        assert!(p.observe(&notice, KEY, Some("me")));
        assert!(p.stale);
        assert!(!p.active());
        assert_eq!(p.status(), Status::Cancelled);
        text.recalled = false;
        assert!(!p.observe(
            &Notice::Revised {
                key: KEY.into(),
                message: text
            },
            KEY,
            Some("me")
        ));
        assert!(
            p.rows
                .iter()
                .flat_map(Row::legs)
                .all(|leg| leg.state == "cancelled")
        );
    }

    #[test]
    fn mixed_failure_only_retries_the_unsuccessful_part_and_interrupt_ends_waiting() {
        let mut p = progress(Some("text"));
        p.rows[0].body.as_mut().unwrap().state = "delivered".into();
        let selected = ["peer".to_owned()];
        assert!(p.needs_file(Some(&selected)));
        assert!(p.interrupt());
        assert!(!p.active());
        assert_eq!(p.status(), Status::Partial);
        assert_eq!(p.rows[0].body.as_ref().unwrap().state, "delivered");
        assert_eq!(p.rows[0].file.as_ref().unwrap().state, "offline");
        assert!(!p.interrupt());
    }

    #[test]
    fn recall_of_standalone_card_keeps_the_independent_text_receipt() {
        let mut p = progress(Some("different"));
        for row in &mut p.rows {
            row.body.as_mut().unwrap().state = "delivered".into();
        }
        assert!(p.observe(
            &Notice::Revised {
                key: KEY.into(),
                message: withdrawn("attachment", None)
            },
            KEY,
            Some("me")
        ));
        assert_eq!(p.status(), Status::Partial);
        assert!(p.stale);
        assert!(p.rows.iter().all(|r| r.body.as_ref().unwrap().ok()));
    }
}
