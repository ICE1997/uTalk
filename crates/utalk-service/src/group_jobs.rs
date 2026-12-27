//! Durable group attachment dispatch. Each scan owns a single source
//! verification cache and releases it before the next user action.
use crate::{delivery::Context, queue::Handoff, roster::Recipients};
use utalk_core::{CheckedOffer, FileSnapshot, GroupPlan, Handle};
use utalk_storage::{
    History,
    group_jobs::{Claim, Job, Trigger},
    journal::Notice,
};
fn error(e: impl std::fmt::Display) -> String {
    e.to_string()
}

async fn failed(
    db: &History,
    claim: &Claim,
    status: &str,
    notify: &impl Fn(Notice),
) -> Result<(), String> {
    if let Some((key, message)) = db.group_failure(claim, status).await.map_err(error)? {
        notify(Notice::Revised { key, message });
    }
    Ok(())
}

// Cache negative results too. A replaced multi-GB source should be hashed
// just once before all affected recipients are marked for re-selection.
pub type Validation = Result<GroupPlan, FileSnapshot>;

pub async fn dispatch(
    db: &History,
    h: &Handle,
    job: Job,
    prepared: &mut Option<Validation>,
    trigger: Trigger,
    notify: &impl Fn(Notice),
) -> Result<(), String> {
    let _room = Handoff::Room(format!("room:{}", job.target.room))
        .lock()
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
    async fn prepare(
        &self,
        job: &mut Job,
        prepared: &mut Option<Validation>,
    ) -> Result<(), String> {
        if self.h.needs_rebind() || self.session.is_some_and(Context::stopping) {
            return Err("网络正在恢复".into());
        }
        let addr = self
            .h
            .group_endpoint(
                &job.target.room,
                &job.target.member,
                job.source.items.is_some(),
            )
            .await
            .map_err(error)?;
        if job.target.addr.is_some_and(|expected| expected != addr) {
            return Err("成员地址已变化，请重新选择文件并确认".into());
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
                _ = ctx.cancelled() => return Err("连接正在恢复".into()),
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
    ) -> Result<(), String> {
        let (db, h, notify) = (self.db, self.h, self.notify);
        if let Err(e) = self.prepare(&mut job, prepared).await {
            if trigger == Trigger::Initial
                && let Some(claim) = db.claim_group(&job, false).await.map_err(error)?
            {
                failed(db, &claim, "offline", notify).await?;
            }
            return Err(e);
        }
        let auto = trigger == Trigger::Online;
        let claim = db
            .claim_group(&job, auto)
            .await
            .map_err(error)?
            .ok_or("任务已取消、过期或正在处理")?;
        let previous = job.previous().to_owned();
        if self.session.is_some_and(Context::stopping) {
            failed(
                db,
                &claim,
                if previous == "queued" {
                    "offline"
                } else {
                    &previous
                },
                notify,
            )
            .await?;
            return Err("连接正在恢复".into());
        }
        let checked = match prepared {
            Some(Ok(v)) => v,
            _ => {
                failed(
                    db,
                    &claim,
                    if previous == "delivered" {
                        "delivered"
                    } else {
                        "changed"
                    },
                    notify,
                )
                .await?;
                return Err("源文件或目录内容已变化，已停止补发，请重新选择".into());
            }
        };
        if let Err(e) = h.invite_group(checked, job.target).await {
            let state = if matches!(e, utalk_core::Error::Closed) {
                "failed"
            } else if previous == "queued" {
                "offline"
            } else {
                &previous
            };
            failed(db, &claim, state, notify).await?;
            return Err(error(e));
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

pub async fn retry_group_batch(
    db: &History,
    handle: &Handle,
    uid: &str,
    recipients: Option<&[String]>,
    interrupted_only: bool,
    notify: &impl Fn(Notice),
) -> Result<usize, String> {
    let mut sent = 0;
    let mut prepared = None;
    let mut last = String::from("暂无可以重试的成员");
    for job in db
        .group_jobs(Trigger::Batch, Some(uid), None, None)
        .await
        .map_err(error)?
    {
        if recipients
            .as_ref()
            .is_some_and(|ids| !ids.contains(&job.target.uid))
            || (interrupted_only && job.previous() != "interrupted")
        {
            continue;
        }
        match dispatch(db, handle, job, &mut prepared, Trigger::Batch, notify).await {
            Ok(()) => sent += 1,
            Err(e) => last = e,
        }
    }
    if sent == 0 { Err(last) } else { Ok(sent) }
}

pub async fn cancel_group_job(
    db: &History,
    handle: Option<&Handle>,
    uid: &str,
    recipient: &str,
    notify: &impl Fn(Notice),
) -> Result<(), String> {
    let job = db
        .group_jobs(Trigger::Batch, Some(uid), Some(recipient), None)
        .await
        .map_err(error)?
        .pop()
        .ok_or("当前任务无法取消")?;
    let claim = db
        .claim_group(&job, false)
        .await
        .map_err(error)?
        .ok_or("任务状态已变化")?;
    // Revoke a surviving pull ticket too. Offline jobs have no active engine.
    if let Some(h) = handle {
        let _ = h.cancel(recipient.to_owned()).await;
    }
    failed(db, &claim, "cancelled", notify).await
}
