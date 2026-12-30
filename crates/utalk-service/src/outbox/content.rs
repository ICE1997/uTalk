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
            QueuedInline::Text(text) => Inline::Text {
                text,
                mentions: vec![],
            },
            QueuedInline::Png(bytes) => {
                let dir = ctx
                    .events
                    .image_directory()
                    .ok_or(Error::Invalid("未设置图片目录"))?;
                let path = attachments::stage_png(&dir, &bytes).await?;
                staged.push(path.clone());
                Inline::Image(path)
            }
            QueuedInline::Picture(snapshot) => {
                let bytes = tokio::select! {
                    _ = ctx.cancelled() => return Err(Error::Reconnecting),
                    image = CheckedOffer::read_image(&snapshot, attachments::IMAGE_LIMIT) =>
                        image.map_err(|_| Error::FileChanged)?,
                };
                // 后续图片、原消息和连接仍需核验。只交给引擎已验证的副本。
                let dir = ctx
                    .events
                    .image_directory()
                    .ok_or(Error::Invalid("未设置图片目录"))?;
                let path = attachments::stage_picture(&dir, &snapshot.path, &bytes).await?;
                staged.push(path.clone());
                Inline::Image(path)
            }
        });
    }
    Ok(ready)
}

async fn discard(staged: Vec<PathBuf>) {
    for path in staged {
        let _ = tokio::fs::remove_file(path).await;
    }
}

/// A text queued at least this long before delivery goes to a 内网通 as an
/// offline message, shown at the time it was written.
const WAITED_MS: i64 = 30_000;

pub(super) fn waited(queued_ms: Option<i64>, now_ms: i64) -> Option<u64> {
    queued_ms
        .filter(|&at| at > 0 && now_ms - at >= WAITED_MS)
        .map(|at| (at / 1000) as u64)
}

async fn handoff(
    ctx: &Context,
    route: &Route,
    key: &str,
    id: i64,
    entry: Entry,
    staged: &mut Vec<PathBuf>,
) -> Result<()> {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64;
    let queued = waited(ctx.db.queued_ms(id).await?, now);
    match entry {
        Entry::Text { text, reply } => {
            let quote = ReplyAccess::Local.reply(&ctx.db, key, reply).await?;
            let peer = live(ctx, route, key, false)?;
            DirectText::new(&peer, text, quote)
                .queued(queued)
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
                match queued {
                    Some(at) => {
                        ctx.handle
                            .queued_native_rich(peer.addr, uid, parts, quote, at)
                            .await?
                    }
                    None => ctx.handle.native_rich(peer.addr, uid, parts, quote).await?,
                }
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
    let result = handoff(ctx, route, key, id, entry, &mut staged).await;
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
        discard(staged).await;
    }
    match outcome {
        Some(status) => ctx.db.finish_queued(id, status).await?,
        None => ctx.db.release_unsubmitted_text(id).await?,
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    #[test]
    fn only_a_text_that_really_waited_carries_its_time() {
        let now = 1_767_000_100_000;
        assert_eq!(super::waited(Some(now - 30_000), now), Some(1_767_000_070));
        assert_eq!(super::waited(Some(now - 29_999), now), None);
        assert_eq!(super::waited(None, now), None);
        assert_eq!(super::waited(Some(0), now), None);
    }

    #[tokio::test]
    async fn queued_image_stages_the_verified_version_and_discards_only_its_copy() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().join("staged");
        let mut staged = Vec::new();
        let mut originals = Vec::new();
        for suffix in ["PNG", "jpg", "jpeg", "webp"] {
            let original = temp.path().join(format!("picked.{suffix}"));
            fs::write(&original, b"reviewed").unwrap();
            let snapshot = CheckedOffer::inspect(&original)
                .await
                .unwrap()
                .snapshot()
                .clone();
            let bytes = CheckedOffer::read_image(&snapshot, attachments::IMAGE_LIMIT)
                .await
                .unwrap();
            fs::write(&original, b"replaced").unwrap();
            let copy = attachments::stage_picture(&dir, &snapshot.path, &bytes)
                .await
                .unwrap();
            assert_eq!(copy.parent(), Some(dir.as_path()));
            assert_eq!(copy.extension(), original.extension());
            assert_eq!(fs::read(&copy).unwrap(), b"reviewed");
            staged.push(copy);
            originals.push(original);
        }
        // A later unsupported part aborts the batch before submission.
        let invalid = temp.path().join("invalid.txt");
        assert!(
            attachments::stage_picture(&dir, &invalid, b"invalid")
                .await
                .is_err()
        );
        discard(staged).await;
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 0);
        for original in originals {
            assert_eq!(fs::read(original).unwrap(), b"replaced");
        }
    }
}
