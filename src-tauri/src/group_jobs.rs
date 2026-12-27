//! The journal owns delivery state. Work runs outside its event loop so a
//! large folder never blocks presence, receipts or transfers in progress.
use crate::{Connection, node};
use std::collections::{HashMap, HashSet};
use tauri::{AppHandle, Emitter, Manager, State};
use utalk_core::{CheckedOffer, FileSnapshot, GroupPlan, Handle, rooms};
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
type Validation = Result<GroupPlan, FileSnapshot>;

pub(super) async fn dispatch(
    db: &History,
    h: &Handle,
    mut job: Job,
    prepared: &mut Option<Validation>,
    trigger: Trigger,
    notify: &impl Fn(Notice),
) -> Result<(), String> {
    if h.needs_rebind() {
        if trigger == Trigger::Initial
            && let Some(claim) = db.claim_group(&job, false).await.map_err(error)?
        {
            failed(db, &claim, "offline", notify).await?;
        }
        return Err("网络正在恢复".into());
    }
    let endpoint = h
        .group_endpoint(
            &job.target.room,
            &job.target.member,
            job.source.items.is_some(),
        )
        .await;
    let addr = match endpoint {
        Ok(a) if job.target.addr.is_none_or(|expected| expected == a) => a,
        other => {
            if trigger == Trigger::Initial
                && let Some(claim) = db.claim_group(&job, false).await.map_err(error)?
            {
                failed(db, &claim, "offline", notify).await?;
            }
            return Err(match other {
                Ok(_) => "成员地址已变化，请重新选择文件并确认".into(),
                Err(e) => e.to_string(),
            });
        }
    };
    // A pass is scoped to this journal event or explicit retry. Never
    // carry a verified source across a subsequent user action or reconnect.
    if prepared.as_ref().is_none_or(|result| match result {
        Ok(plan) => plan.snapshot != job.source,
        Err(changed) => changed != &job.source,
    }) {
        *prepared = Some(
            CheckedOffer::inspect(&job.source.path)
                .await
                .ok()
                .filter(|offer| offer.snapshot() == &job.source)
                .map(GroupPlan::verified)
                .ok_or_else(|| job.source.clone()),
        );
    }
    let auto = trigger == Trigger::Online;
    let claim = db
        .claim_group(&job, auto)
        .await
        .map_err(error)?
        .ok_or("任务已取消、过期或正在处理")?;
    let previous = job.previous().to_owned();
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
    job.target.addr = Some(addr);
    if let Err(e) = checked.invite(h, job.target).await {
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

#[derive(Default)]
pub(super) struct Ready {
    live: HashMap<String, (std::net::SocketAddrV4, String, bool, bool)>,
    synced: HashSet<String>,
    disk: std::sync::Arc<tokio::sync::Mutex<()>>,
}
impl Ready {
    pub(super) fn observe(&mut self, app: &AppHandle, h: &Handle, n: &Notice) {
        let mut card = None;
        let mut prepared = None;
        let mut member = None;
        let mut room = None;
        let mut trigger = Trigger::Online;
        match n {
            Notice::Message { message, .. } => {
                let Some(t) = message
                    .transfer
                    .as_deref()
                    .filter(|t| t.outgoing && t.group_share.as_ref().is_some_and(|s| s.durable))
                else {
                    return;
                };
                prepared = t
                    .group_share
                    .as_ref()
                    .and_then(|link| link.plan.as_deref())
                    .cloned()
                    .map(Ok);
                card = Some(t.uid.clone());
                trigger = Trigger::Initial;
            }
            Notice::Offline { key, .. } => {
                self.live.remove(key);
                return;
            }
            Notice::Online { key, peer } => {
                let Some(id) = peer
                    .classic_group_uid()
                    .filter(|_| !peer.changed)
                    .map(str::to_owned)
                else {
                    self.live.remove(key);
                    return;
                };
                let route = (
                    peer.addr,
                    id.clone(),
                    peer.native_file_port
                        .or(peer.native_info.group_port)
                        .is_some(),
                    peer.native_info
                        .folder_port
                        .or(peer.native_info.group_folder_port)
                        .is_some(),
                );
                if self.live.insert(key.clone(), route.clone()).as_ref() == Some(&route)
                    || !route.2 && !route.3
                {
                    return;
                }
                member = Some(id);
            }
            Notice::Room { seat } => {
                if seat.state != rooms::State::Active
                    || !seat.native.as_ref().is_some_and(|v| v.synced)
                {
                    self.synced.remove(&seat.room.id);
                    return;
                }
                if !self.synced.insert(seat.room.id.clone()) {
                    return;
                }
                room = Some(seat.room.id.clone());
            }
            _ => return,
        }
        let (app, handle, disk) = (app.clone(), h.clone(), self.disk.clone());
        tauri::async_runtime::spawn(async move {
            let _guard = disk.lock().await;
            let db = app.state::<History>();
            let emit = |notice| {
                if let Some(mcp) = app.try_state::<crate::mcp::Bridge>() {
                    mcp.observe(&notice);
                }
                let _ = app.emit("utalk-event", &notice);
            };
            let jobs = match db
                .group_jobs(trigger, card.as_deref(), None, member.as_deref())
                .await
            {
                Ok(v) => v,
                Err(e) => {
                    emit(Notice::Warning { detail: error(e) });
                    return;
                }
            };
            for job in jobs {
                if room.as_ref().is_some_and(|r| r != &job.target.room) {
                    continue;
                }
                if let Err(e) = dispatch(&db, &handle, job, &mut prepared, trigger, &emit).await
                    && trigger == Trigger::Initial
                {
                    emit(Notice::Warning { detail: e });
                }
            }
        });
    }
}
#[tauri::command]
pub(super) async fn retry_group_batch(
    app: AppHandle,
    db: State<'_, History>,
    state: State<'_, Connection>,
    uid: String,
    recipients: Option<Vec<String>>,
    interrupted_only: Option<bool>,
) -> Result<usize, String> {
    let handle = node(&state).await?;
    let mut sent = 0;
    let mut prepared = None;
    let mut last = String::from("暂无可以重试的成员");
    let notify = |n| {
        if let Some(mcp) = app.try_state::<crate::mcp::Bridge>() {
            mcp.observe(&n);
        }
        let _ = app.emit("utalk-event", &n);
    };
    for job in db
        .group_jobs(Trigger::Batch, Some(&uid), None, None)
        .await
        .map_err(error)?
    {
        if recipients
            .as_ref()
            .is_some_and(|ids| !ids.contains(&job.target.uid))
            || (interrupted_only.unwrap_or(false) && job.previous() != "interrupted")
        {
            continue;
        }
        match dispatch(&db, &handle, job, &mut prepared, Trigger::Batch, &notify).await {
            Ok(()) => sent += 1,
            Err(e) => last = e,
        }
    }
    if sent == 0 { Err(last) } else { Ok(sent) }
}

#[tauri::command]
pub(super) async fn cancel_group_job(
    app: AppHandle,
    state: State<'_, Connection>,
    db: State<'_, History>,
    uid: String,
    recipient: String,
) -> Result<(), String> {
    let job = db
        .group_jobs(Trigger::Batch, Some(&uid), Some(&recipient), None)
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
    if let Ok(h) = node(&state).await {
        let _ = h.cancel(recipient.clone()).await;
    }
    failed(&db, &claim, "cancelled", &|n| {
        if let Some(mcp) = app.try_state::<crate::mcp::Bridge>() {
            mcp.observe(&n);
        }
        let _ = app.emit("utalk-event", &n);
    })
    .await
}
