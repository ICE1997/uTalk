//! Desktop room text retries only accept the original journal member IDs.
use crate::{Error, Result, delivery::Context, queue::Handoff, roster::Recipients};
use std::collections::HashSet;
use tokio::sync::OwnedMutexGuard;
use utalk_core::{Error as EngineError, Handle};
use utalk_storage::{History, journal::Notice, room_text::Task};

// The post guard spans claim -> actor acceptance or immediate failure.
// Withdrawal holds the same guard until the journal revokes future retries.
pub(crate) async fn handoff(id: i64) -> OwnedMutexGuard<()> {
    Handoff::Post(id).lock().await
}

async fn dispatch(
    db: &History,
    h: &Handle,
    task: &Task,
    auto: Option<&Context>,
    revised: &impl Fn(Notice),
    changed: &impl Fn(&str),
) -> Result<()> {
    let _guard = if let Some(ctx) = auto {
        tokio::select! {
            _ = ctx.cancelled() => return Err(Error::Reconnecting),
            guard = handoff(task.id) => guard,
        }
    } else {
        handoff(task.id).await
    };
    if h.needs_rebind() || auto.is_some_and(Context::stopping) {
        return Err(Error::NetworkRecovering);
    }
    let (post, retry) = db
        .claim_room_text(task, auto.is_some())
        .await?
        .ok_or(Error::Invalid("任务已失效、引用不可用或群名单尚未同步"))?;
    let claim = retry.claim.clone();
    let result = if auto.is_some_and(Context::stopping) {
        Err(EngineError::Offline)
    } else {
        h.retry_room_text(post, retry).await
    };
    if let Err(e) = result {
        let uncertain = !matches!(
            e,
            EngineError::Offline
                | EngineError::Identity
                | EngineError::Room(_)
                | EngineError::Inactive
        );
        if let Some((key, message)) = db.room_text_failed(&claim, uncertain).await? {
            if uncertain {
                revised(Notice::Revised { key, message });
            } else {
                changed(&key);
            }
        }
        return Err(e.into());
    }
    Ok(())
}

pub(crate) async fn scan(ctx: &Context, key: &str, recipients: &Recipients) {
    let tasks = match ctx
        .db
        .room_text_tasks(recipients.single(), Some(key), true)
        .await
    {
        Ok(tasks) => tasks,
        Err(e) => return ctx.warn(e),
    };
    for task in tasks.into_iter().filter(|t| recipients.contains(&t.member)) {
        if ctx.stopping() {
            break;
        }
        let _ = dispatch(
            &ctx.db,
            &ctx.handle,
            &task,
            Some(ctx),
            &|n| ctx.events.notice(n),
            &|key| ctx.events.changed(key),
        )
        .await;
    }
}

fn selected(members: &[String]) -> Result<HashSet<&String>> {
    let selected: HashSet<_> = members.iter().collect();
    if selected.is_empty()
        || selected.len() != members.len()
        || members.iter().any(String::is_empty)
    {
        return Err(Error::Invalid("请选择原消息中不同的收件人"));
    }
    Ok(selected)
}

pub async fn retry(
    db: &History,
    h: &Handle,
    key: &str,
    id: i64,
    members: &[String],
    revised: &impl Fn(Notice),
    changed: &impl Fn(&str),
) -> Result<usize> {
    let selected = selected(members)?;
    let _room = Handoff::Room(key.to_owned()).lock().await;
    let tasks = db.room_text_query(None, Some(key), false, Some(id)).await?;
    let mut last = Error::Invalid("没有可重试的收件人");
    let mut sent = 0;
    for task in tasks
        .iter()
        .filter(|t| t.id == id && selected.contains(&t.member))
    {
        match dispatch(db, h, task, None, revised, changed).await {
            Ok(()) => sent += 1,
            Err(e) => last = e,
        }
    }
    if sent == 0 { Err(last) } else { Ok(sent) }
}

pub async fn cancel(
    db: &History,
    key: String,
    id: i64,
    members: &[String],
    revised: &impl Fn(Notice),
) -> Result<usize> {
    selected(members)?;
    let (message, count) = db
        .cancel_room_text(&key, id, members)
        .await?
        .ok_or(Error::Invalid("没有可取消的收件人"))?;
    revised(Notice::Revised { key, message });
    Ok(count)
}
