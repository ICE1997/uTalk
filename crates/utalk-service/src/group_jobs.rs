//! Durable group attachment dispatch. Each scan owns a single source
//! verification cache and releases it before the next user action.
use crate::{Error, Result, delivery::Context, queue::Handoff, roster::Recipients};
use std::collections::HashSet;
use utalk_core::{CheckedOffer, FileSnapshot, GroupPlan, Handle};
use utalk_storage::{
    History,
    group_jobs::{Claim, Job, MemberStatus, Trigger},
    journal::Notice,
};

async fn finish_claim(
    db: &History,
    claim: &Claim,
    status: MemberStatus,
    notify: &impl Fn(Notice),
) -> Result<()> {
    if let Some((key, message)) = db.finish_group_claim(claim, status).await? {
        notify(Notice::Revised { key, message });
    }
    Ok(())
}

// Cache negative results too. A replaced multi-GB source should be hashed
// just once before all affected recipients are marked for re-selection.
type Validation = std::result::Result<GroupPlan, FileSnapshot>;

async fn dispatch(
    handoffs: &crate::Handoffs,
    db: &History,
    h: &Handle,
    job: Job,
    prepared: &mut Option<Validation>,
    trigger: Trigger,
    notify: &impl Fn(Notice),
) -> Result<()> {
    let _room = handoffs
        .lock(Handoff::Room(format!("room:{}", job.target.room)))
        .await;
    let run = Attempt {
        db,
        h,
        notify,
        session: None,
    };
    run.send(job, prepared, trigger).await
}

struct Attempt<'a, F> {
    db: &'a History,
    h: &'a Handle,
    notify: &'a F,
    session: Option<&'a Context>,
}

impl<F: Fn(Notice)> Attempt<'_, F> {
    // Only the initial durable offer owns queued rows. Any failed preflight
    // must make those rows actionable even if shutdown wins the race.
    async fn prepare(&self, job: &mut Job, prepared: &mut Option<Validation>) -> Result<()> {
        if self.h.needs_rebind() || self.session.is_some_and(Context::stopping) {
            return Err(Error::NetworkRecovering);
        }
        let addr = self
            .h
            .group_endpoint(
                &job.target.room,
                &job.target.member,
                job.source.items.is_some(),
            )
            .await?;
        if job.target.addr.is_some_and(|expected| expected != addr) {
            return Err(Error::Invalid("成员地址已变化，请重新选择文件并确认"));
        }
        job.target.addr = Some(addr);
        if prepared.as_ref().is_some_and(|result| match result {
            Ok(plan) => plan.snapshot == job.source,
            Err(changed) => changed == &job.source,
        }) {
            return Ok(());
        }
        let inspection = CheckedOffer::inspect(&job.source.path);
        let outcome = if let Some(ctx) = self.session {
            tokio::select! {
                _ = ctx.cancelled() => return Err(Error::Reconnecting),
                result = inspection => result,
            }
        } else {
            inspection.await
        };
        *prepared = Some(
            outcome
                .ok()
                .filter(|offer| offer.snapshot() == &job.source)
                .map(CheckedOffer::into_plan)
                .ok_or_else(|| job.source.clone()),
        );
        Ok(())
    }

    async fn send(
        &self,
        mut job: Job,
        prepared: &mut Option<Validation>,
        trigger: Trigger,
    ) -> Result<()> {
        if let Err(error) = self.prepare(&mut job, prepared).await {
            if trigger == Trigger::Initial
                && let Some(claim) = self.db.claim_group(&job, trigger).await?
            {
                finish_claim(self.db, &claim, MemberStatus::Offline, self.notify).await?;
            }
            return Err(error);
        }
        let claim = self
            .db
            .claim_group(&job, trigger)
            .await?
            .ok_or(Error::ClaimLost)?;
        let previous = job.previous();
        // 首次投递中断后转为离线待发。手动重试若未提交，则恢复原来的成员状态。
        let restore = match previous {
            MemberStatus::Queued => MemberStatus::Offline,
            state => state,
        };
        if self.session.is_some_and(Context::stopping) {
            finish_claim(self.db, &claim, restore, self.notify).await?;
            return Err(Error::Reconnecting);
        }
        let Some(Ok(checked)) = prepared else {
            let state = if previous == MemberStatus::Delivered {
                MemberStatus::Delivered
            } else {
                MemberStatus::Changed
            };
            finish_claim(self.db, &claim, state, self.notify).await?;
            return Err(Error::Invalid(
                "源文件或目录内容已变化，已停止补发，请重新选择",
            ));
        };
        if let Err(error) = self.h.invite_group(checked, job.target).await {
            let state = match error {
                utalk_core::Error::Closed => MemberStatus::Failed,
                _ => restore,
            };
            finish_claim(self.db, &claim, state, self.notify).await?;
            return Err(error.into());
        }
        Ok(())
    }
}

pub(crate) async fn initial(ctx: &Context, card: &str, plan: Option<GroupPlan>) {
    let jobs = ctx
        .db
        .group_jobs(Trigger::Initial, Some(card), None, None)
        .await;
    match jobs {
        Ok(jobs) => scan(ctx, jobs, Trigger::Initial, plan.map(Ok)).await,
        Err(e) => ctx.warn(e),
    }
}

pub(crate) async fn retry_online(ctx: &Context, key: &str, recipients: &Recipients) {
    match ctx.db.group_jobs_for_room(key, recipients.single()).await {
        Ok(jobs) => {
            scan(
                ctx,
                jobs.into_iter()
                    .filter(|j| recipients.contains(&j.target.member)),
                Trigger::Online,
                None,
            )
            .await
        }
        Err(e) => ctx.warn(e),
    }
}

async fn scan(
    ctx: &Context,
    jobs: impl IntoIterator<Item = Job>,
    trigger: Trigger,
    mut prepared: Option<Validation>,
) {
    let attempt = Attempt {
        db: &ctx.db,
        h: &ctx.handle,
        notify: &|n| ctx.events.notice(n),
        session: Some(ctx),
    };
    for job in jobs {
        if trigger == Trigger::Online && ctx.stopping() {
            break;
        }
        if let Err(e) = attempt.send(job, &mut prepared, trigger).await
            && trigger == Trigger::Initial
            && !ctx.stopping()
        {
            ctx.warn(e);
        }
    }
}

/// A delegated retry must match the original task and its member together.
pub struct Recipient {
    pub uid: String,
    pub member: String,
}

pub enum Selection<'a> {
    Tasks {
        ids: Option<&'a [String]>,
        interrupted_only: bool,
    },
    Approved(&'a [Recipient]),
}

impl Selection<'_> {
    fn includes(&self, uid: &str, member: &str, previous: MemberStatus) -> bool {
        match self {
            Self::Tasks {
                ids,
                interrupted_only,
            } => {
                (!*interrupted_only || previous == MemberStatus::Interrupted)
                    && ids.is_none_or(|v| v.iter().any(|id| id == uid))
            }
            Self::Approved(pairs) => pairs.iter().any(|p| p.uid == uid && p.member == member),
        }
    }
}

pub struct RetryReport {
    pub started: HashSet<String>,
    last: Option<Error>,
}

impl RetryReport {
    pub fn count(self) -> Result<usize> {
        if self.started.is_empty() {
            Err(self.last.unwrap_or(Error::Invalid("暂无可以重试的成员")))
        } else {
            Ok(self.started.len())
        }
    }
}

pub async fn retry_batch(
    handoffs: &crate::Handoffs,
    db: &History,
    handle: &Handle,
    card: &str,
    selection: Selection<'_>,
    notify: &impl Fn(Notice),
) -> Result<RetryReport> {
    let mut prepared = None;
    let mut report = RetryReport {
        started: HashSet::new(),
        last: None,
    };
    let jobs = db
        .group_jobs(Trigger::Batch, Some(card), None, None)
        .await?;
    for job in jobs {
        if !selection.includes(&job.target.uid, &job.target.member, job.previous()) {
            continue;
        }
        let uid = job.target.uid.clone();
        match dispatch(
            handoffs,
            db,
            handle,
            job,
            &mut prepared,
            Trigger::Batch,
            notify,
        )
        .await
        {
            Ok(()) => {
                report.started.insert(uid);
            }
            Err(e) => report.last = Some(e),
        }
    }
    Ok(report)
}

/// Look up original attachment paths, room and tickets only in the journal.
pub async fn retry_file(
    handoffs: &crate::Handoffs,
    db: &History,
    handle: &Handle,
    uid: &str,
    recipient: Option<String>,
    to_direct: bool,
    notify: &impl Fn(Notice),
) -> Result<()> {
    let mut item = db.transfer(uid).await?;
    let link = item
        .group_share
        .as_ref()
        .ok_or(Error::Invalid("此附件没有原生群下载信息"))?;
    if db.transfer_peer(uid).await?.0 != format!("room:{}", link.room) {
        return Err(Error::Invalid("原群消息已失效"));
    }
    if item.outgoing {
        let recipient = recipient.ok_or(Error::Invalid("请选择原收件人"))?;
        if link.durable {
            let trigger = if to_direct {
                Trigger::Direct
            } else {
                Trigger::Manual
            };
            let job = db
                .group_jobs(trigger, Some(uid), Some(&recipient), None)
                .await?
                .pop()
                .ok_or(Error::Invalid("原任务已失效或正在处理，请核对群成员"))?;
            return dispatch(handoffs, db, handle, job, &mut None, trigger, notify).await;
        }
        item.uid = recipient;
    } else if recipient.is_some() {
        return Err(Error::Invalid("接收任务不支持转发"));
    }
    // 继续: an interrupted incoming card receives into the directory that
    // holds its checkpoint, so the transfer layer can resume from it.
    let resume = continue_dir(&item);
    if to_direct {
        handle.retry_group_as_direct(item).await?;
    } else {
        handle.retry_group(item).await?;
    }
    if let Some(dir) = resume {
        handle.accept(uid.to_owned(), dir).await?;
    }
    Ok(())
}

/// Where an interrupted incoming group card can continue, if that
/// directory still exists.
fn continue_dir(item: &utalk_core::Transfer) -> Option<std::path::PathBuf> {
    item.continue_dir()
        .filter(|dir| dir.is_dir())
        .map(ToOwned::to_owned)
}

pub async fn cancel_group_job(
    db: &History,
    handle: Option<&Handle>,
    uid: &str,
    recipient: &str,
    notify: &impl Fn(Notice),
) -> Result<()> {
    let job = db
        .group_jobs(Trigger::Batch, Some(uid), Some(recipient), None)
        .await?
        .pop()
        .ok_or(Error::Invalid("当前任务无法取消"))?;
    let claim = db
        .claim_group(&job, Trigger::Batch)
        .await?
        .ok_or(Error::Invalid("任务状态已变化"))?;
    // Revoke a surviving pull ticket too. Offline jobs have no active engine.
    if let Some(h) = handle {
        let _ = h.cancel(recipient.to_owned()).await;
    }
    finish_claim(db, &claim, MemberStatus::Cancelled, notify).await
}

#[cfg(test)]
mod tests {
    use super::{MemberStatus, Recipient, Selection};

    #[test]
    fn approved_retry_matches_pairs_and_never_crosses_members() {
        let pairs = [
            Recipient {
                uid: "u1".into(),
                member: "alice".into(),
            },
            Recipient {
                uid: "u2".into(),
                member: "bob".into(),
            },
        ];
        let approved = Selection::Approved(&pairs);
        assert!(approved.includes("u2", "bob", MemberStatus::Offline));
        assert!(!approved.includes("u2", "alice", MemberStatus::Offline));
        assert!(!approved.includes("u1", "bob", MemberStatus::Interrupted));
        assert!(!Selection::Approved(&[]).includes("u1", "alice", MemberStatus::Failed));
        let only_interrupted = Selection::Tasks {
            ids: None,
            interrupted_only: true,
        };
        assert!(only_interrupted.includes("u1", "alice", MemberStatus::Interrupted));
        assert!(!only_interrupted.includes("u1", "alice", MemberStatus::Offline));
    }
}
