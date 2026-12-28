//! Convert only a confirmed direct document. Never persist WebView tokens
//! or expose local paths to callers. No row is visible before the batch commits.
use super::{Composition, Part, Picked, Report, remember, rich_run, take_selected};
use crate::error::{CommandError, CommandResult};
use crate::{Connection, outbox, security::Vault};
use std::collections::VecDeque;
use tauri::{AppHandle, Manager};
use utalk_core::{CheckedOffer, FileSnapshot};
use utalk_storage::{
    History,
    outbox::{Entry, QueuedInline},
};

async fn snapshot(file: &Picked, picture: bool) -> CommandResult<FileSnapshot> {
    if picture {
        file.picture_path().await?;
    } else {
        file.check().await?;
    }
    let source = file.source();
    let checked = CheckedOffer::inspect(source.path)
        .await
        .map_err(CommandError::from)?;
    if source.folder != checked.folder() {
        return Err(CommandError::conflict("所选文件夹已变化，请重新选择"));
    }
    file.check().await?;
    Ok(checked.snapshot().clone())
}

// Classic supports inline images. Encrypted direct peers use separate offers,
// just like the online composer. A reply belongs to the first text-bearing row.
async fn entries(
    parts: Vec<Part<Vec<u8>>>,
    mut reply: Option<i64>,
    native: bool,
    files: &[Picked],
) -> CommandResult<Vec<Entry>> {
    let mut parts = VecDeque::from(parts);
    let mut picks = files.iter();
    let mut result = Vec::new();
    while !parts.is_empty() {
        let len = if native {
            rich_run(parts.make_contiguous()).max(1)
        } else {
            1
        };
        let mut inline = Vec::with_capacity(len);
        let mut text_present = false;
        for part in parts.drain(..len) {
            match part {
                Part::Text { text, mentions } if mentions.is_empty() => {
                    if len == 1 {
                        result.push(Entry::Text {
                            text,
                            reply: reply.take(),
                        });
                    } else {
                        text_present = true;
                        inline.push(QueuedInline::Text(text));
                    }
                }
                Part::Image { data } => inline.push(QueuedInline::Png(data)),
                Part::File { picture, .. } => {
                    let selected = picks
                        .next()
                        .ok_or_else(|| CommandError::conflict("请重新选择附件"))?;
                    let source = snapshot(selected, picture).await?;
                    if picture {
                        inline.push(QueuedInline::Picture(source));
                    } else {
                        result.push(Entry::File(source));
                    }
                }
                _ => return Err(CommandError::invalid("单聊不支持群成员操作")),
            }
        }
        if !inline.is_empty() {
            let quote = if text_present { reply.take() } else { None };
            result.push(Entry::Rich {
                parts: inline,
                reply: quote,
            });
        }
    }
    Ok(result)
}

pub(super) async fn enqueue(
    app: &AppHandle,
    state: &Connection,
    db: &History,
    draft: Composition<Vec<u8>>,
    tokens: Vec<String>,
) -> CommandResult<Report> {
    let Composition {
        key,
        peer,
        parts,
        reply,
        ..
    } = draft;
    let submitted = parts.len();
    let vault = app.state::<Vault>();
    outbox::check_recipient(&vault, &key, &peer)?;
    let selected = if tokens.is_empty() {
        vec![]
    } else {
        take_selected(&mut state.lock().await.picked, &tokens)?
    };
    let result = async {
        let native = peer.fingerprint.is_none() && peer.nwt_uid.is_some();
        let rows = entries(parts, reply, native, &selected).await?;
        outbox::check_recipient(&vault, &key, &peer)?;
        db.schedule_composition(&key, &peer, &rows)
            .await
            .map_err(CommandError::from)
    }
    .await;
    if let Err(error) = result {
        remember(&mut state.lock().await.picked, &selected);
        return Err(error);
    }
    outbox::queue_changed(app, &key).await;
    Ok(Report {
        submitted,
        error: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(s: &str) -> Part<Vec<u8>> {
        Part::Text {
            text: s.into(),
            mentions: vec![],
        }
    }
    fn image() -> Part<Vec<u8>> {
        Part::Image { data: vec![1] }
    }

    #[tokio::test]
    async fn native_inline_runs_and_secure_parts_use_different_boundaries() {
        let parts = || vec![image(), text("a"), image(), text("b")];
        let classic = entries(parts(), Some(5), true, &[]).await.unwrap();
        assert!(matches!(&classic[..], [Entry::Rich { parts, reply: Some(5) }] if parts.len()==4));
        let secure = entries(parts(), Some(5), false, &[]).await.unwrap();
        assert!(matches!(
            &secure[..],
            [
                Entry::Rich { reply: None, .. },
                Entry::Text { reply: Some(5), .. },
                Entry::Rich { reply: None, .. },
                Entry::Text { reply: None, .. }
            ]
        ));
        let mut many: Vec<_> = (0..17).map(|_| image()).collect();
        many.push(text("tail"));
        let rows = entries(many, Some(8), true, &[]).await.unwrap();
        assert!(matches!(&rows[..], [
            Entry::Rich { parts, reply:None }, Entry::Rich { reply:Some(8),.. }
        ] if parts.len()==16));
    }

    #[tokio::test]
    async fn files_split_documents_and_a_changed_source_invalidates_the_batch() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("notes.txt");
        std::fs::write(&path, "one").unwrap();
        let files = crate::selection::inspect(vec![path.clone()]).await.unwrap();
        let parts = || {
            vec![
                text("a"),
                image(),
                Part::File {
                    token: "picked".into(),
                    picture: false,
                },
                text("b"),
            ]
        };
        let rows = entries(parts(), Some(9), true, &files).await.unwrap();
        assert!(matches!(
            &rows[..],
            [
                Entry::Rich { reply: Some(9), .. },
                Entry::File(_),
                Entry::Text { reply: None, .. }
            ]
        ));
        std::fs::write(path, "changed").unwrap();
        assert!(entries(parts(), Some(9), true, &files).await.is_err());
    }
}
