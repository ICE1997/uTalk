//! 图文只保存原始段落与必要的快照。列表中的 [图片] 仅供展示，不能还原为发送内容。
use super::{attachments::snapshot_name, recipient::validate_text};
use crate::{Error, Result};
use sqlx::SqliteConnection;
use utalk_domain::FileSnapshot;

const IMAGE_LIMIT: usize = 16 * 1024 * 1024;
const PASTE_LIMIT: usize = 48 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum QueuedInline {
    Text(String),
    Png(Vec<u8>),
    Picture(FileSnapshot),
}

fn valid_png(bytes: &[u8]) -> bool {
    if !(33..=IMAGE_LIMIT).contains(&bytes.len())
        || !bytes.starts_with(b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR")
    {
        return false;
    }
    let width = u32::from_be_bytes(bytes[16..20].try_into().unwrap());
    let height = u32::from_be_bytes(bytes[20..24].try_into().unwrap());
    (1..=16384).contains(&width) && (1..=16384).contains(&height) && width * height <= 32_000_000
}

pub(super) fn preview(
    parts: &[QueuedInline],
    quoted: bool,
    pasted: &mut usize,
) -> Result<(String, i64, usize)> {
    if parts.is_empty() || parts.len() > 33 {
        return Err(Error::InvalidPending);
    }
    let mut body = String::new();
    let mut images = 0;
    let mut text_chars = 0;
    for part in parts {
        match part {
            QueuedInline::Text(text) => {
                validate_text(text)?;
                body.push_str(text);
                text_chars += text.chars().count();
                continue;
            }
            QueuedInline::Png(bytes) => {
                if !valid_png(bytes) || bytes.len() > PASTE_LIMIT - *pasted {
                    return Err(Error::InvalidPending);
                }
                *pasted += bytes.len();
            }
            QueuedInline::Picture(file) => {
                snapshot_name(file)?;
                if file.items.is_some() || file.size > IMAGE_LIMIT as u64 {
                    return Err(Error::InvalidPending);
                }
            }
        }
        body.push_str("[图片]");
        images += 1;
    }
    if !(1..=16).contains(&images) || (quoted && text_chars == 0) {
        return Err(Error::InvalidPending);
    }
    Ok((body, images, text_chars))
}

pub(super) async fn store(
    db: &mut SqliteConnection,
    id: i64,
    parts: &[QueuedInline],
) -> Result<()> {
    for (index, part) in parts.iter().enumerate() {
        let (text, png, snapshot) = match part {
            QueuedInline::Text(text) => (Some(text.as_str()), None, None),
            QueuedInline::Png(bytes) => (None, Some(bytes.as_slice()), None),
            QueuedInline::Picture(file) => (None, None, Some(serde_json::to_string(file)?)),
        };
        sqlx::query("INSERT INTO outbox_inline(id,position,body,png,snapshot) VALUES(?,?,?,?,?)")
            .bind(id)
            .bind(index as i64)
            .bind(text)
            .bind(png)
            .bind(snapshot)
            .execute(&mut *db)
            .await?;
    }
    Ok(())
}

pub(super) async fn load(db: &mut SqliteConnection, id: i64) -> Result<Vec<QueuedInline>> {
    let rows = sqlx::query_as::<_, (Option<String>, Option<Vec<u8>>, Option<String>)>(
        "SELECT body,png,snapshot FROM outbox_inline WHERE id=? ORDER BY position",
    )
    .bind(id)
    .fetch_all(db)
    .await?;
    rows.into_iter()
        .map(|row| match row {
            (Some(text), None, None) => Ok(QueuedInline::Text(text)),
            (None, Some(bytes), None) => Ok(QueuedInline::Png(bytes)),
            (None, None, Some(json)) => Ok(QueuedInline::Picture(serde_json::from_str(&json)?)),
            _ => Err(Error::InvalidPending),
        })
        .collect()
}
