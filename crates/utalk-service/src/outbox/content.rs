//! A claim covers exactly one wire submission, even if a native document
//! contains several images. Render from original segments, never its preview.
use super::{Context, Entry, Error, Result, Route, SubmissionMode, available};
use crate::{attachments, compose::ReplyAccess, routing::DirectText};
use std::path::PathBuf;
use utalk_core::{CheckedOffer, Peer, rooms::Inline};
use utalk_storage::outbox::{QueuedInline, TextSubmission};

fn live(ctx: &Context, route: &Route, key: &str, images: bool) -> Result<Peer> {
    let peer = route.peer()?;
    ctx.authorize(key, &peer)?;
    if !(peer.native_chat || peer.fingerprint.is_some()) || (images && !available(&peer, false)) {
        return Err(Error::Offline);
    }
    Ok(peer)
}

async fn prepare(
    ctx: &Context,
    parts: Vec<QueuedInline>,
    staged: &mut Vec<PathBuf>,
) -> Result<Vec<Inline>> {
    let mut ready = Vec::with_capacity(parts.len());
    for part in parts {
        ready.push(match part {
            QueuedInline::Text(text) => Inline::Text { text, mentions: vec![] },
            QueuedInline::Png(bytes) => {
                let dir = ctx.events.image_directory().ok_or(Error::Invalid("未设置图片目录"))?;
                let path = attachments::stage_png(&dir, &bytes).await?;
                staged.push(path.clone());
                Inline::Image(path)
            }
            QueuedInline::Picture(snapshot) => {
                let checked = tokio::select! {
                    _ = ctx.cancelled() => return Err(Error::Reconnecting),
                    file = CheckedOffer::inspect(&snapshot.path) => file.map_err(|_| Error::FileChanged)?,
                };
                if checked.snapshot() != &snapshot {
                    return Err(Error::FileChanged);
                }
                Inline::Image(snapshot.path)
            }
        });
    }
    Ok(ready)
}

async fn handoff(
    ctx: &Context,
    route: &Route,
    key: &str,
    entry: Entry,
    staged: &mut Vec<PathBuf>,
) -> Result<()> {
    match entry {
        Entry::Text { text, reply } => {
            let quote = ReplyAccess::Local.reply(&ctx.db, key, reply).await?;
            let peer = live(ctx, route, key, false)?;
            DirectText::new(&peer, text, quote)
                .submit(&ctx.handle)
                .await?;
        }
        Entry::Rich { parts, reply } => {
            let parts = prepare(ctx, parts, staged).await?;
            // Re-read the quote and route after hashing: recalls and replacement
            // announcements may have arrived during disk I/O.
            let quote = ReplyAccess::Local.reply(&ctx.db, key, reply).await?;
            let peer = live(ctx, route, key, true)?;
            if let [Inline::Image(path)] = parts.as_slice() {
                ctx.handle.offer_for(&peer, path.clone(), true).await?;
            } else {
                let uid = peer.nwt_uid.ok_or(Error::RouteChanged)?;
                if !peer.native_chat || peer.fingerprint.is_some() {
                    return Err(Error::RouteChanged);
                }
                ctx.handle.native_rich(peer.addr, uid, parts, quote).await?;
            }
        }
        Entry::File(_) => return Err(Error::Invalid("附件必须使用文件通道")),
    }
    Ok(())
}

pub(super) async fn send(
    ctx: &Context,
    route: &Route,
    key: &str,
    id: i64,
    mode: SubmissionMode,
    entry: Entry,
) -> Result<()> {
    use utalk_core::Error as Wire;
    let mut staged = Vec::new();
    let result = handoff(ctx, route, key, entry, &mut staged).await;
    // Closed can mean the actor received the message but its answer was lost.
    // Never silently re-arm that row or unlink an image still in use.
    let outcome = match &result {
        Ok(()) => Some(TextSubmission::Accepted),
        Err(Error::Transport(Wire::Closed | Wire::Io(_))) => Some(TextSubmission::Unknown),
        Err(
            Error::Recalled | Error::FileChanged | Error::Storage(utalk_storage::Error::Missing),
        ) => Some(TextSubmission::Changed),
        Err(
            Error::Offline
            | Error::Blocked
            | Error::Reconnecting
            | Error::Transport(Wire::Offline | Wire::Identity),
        ) if mode == SubmissionMode::Automatic => None,
        Err(_) => Some(TextSubmission::Failed),
    };
    if !matches!(
        outcome,
        Some(TextSubmission::Accepted | TextSubmission::Unknown)
    ) {
        for path in staged {
            let _ = tokio::fs::remove_file(path).await;
        }
    }
    match outcome {
        Some(status) => ctx.db.finish_queued(id, status).await?,
        None => ctx.db.release_unsubmitted_text(id).await?,
    }
    result
}
