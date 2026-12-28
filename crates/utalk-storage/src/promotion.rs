//! Keep the received text in messages.body. Only the display boundary of
//! matching messages is cached, and it can be rebuilt from older databases.
use super::Result;
use sqlx::SqliteConnection;

const TEXT: &str = "--我在用内网通，比飞鸽改进了很多，你看看。";
const LINK: &str = "http://www.51nwt.com/feige.htm";

fn visible_body(raw: &str) -> Option<&str> {
    let before_link = raw
        .trim_end_matches([' ', '\t', '\r', '\n'])
        .strip_suffix(LINK)?;
    let prefix = before_link
        .trim_end_matches([' ', '\t', '\r', '\n'])
        .strip_suffix(TEXT)?;
    // Do not turn a standalone example of the promotion into a blank bubble.
    (!prefix.trim().is_empty()).then_some(prefix)
}

pub(super) async fn record(
    db: &mut SqliteConnection,
    id: i64,
    raw: &str,
) -> Result<Option<String>> {
    let Some(visible) = visible_body(raw) else {
        return Ok(None);
    };
    // SQLite substr on TEXT counts Unicode code points, not UTF-8 bytes.
    sqlx::query("INSERT INTO nwt_promotion(id,visible_chars) VALUES(?,?)")
        .bind(id)
        .bind(visible.chars().count() as i64)
        .execute(db)
        .await?;
    Ok(Some(visible.to_owned()))
}

pub(super) async fn rebuild(db: &mut SqliteConnection) -> Result<()> {
    // Only run on first upgrade or restore. Limit memory on large histories.
    // The baseline migration runs this too: keep the SQL valid for version 1.
    let mut after = 0_i64;
    loop {
        let rows: Vec<(i64, String)> = sqlx::query_as(
            "SELECT m.id,m.body FROM messages m JOIN conversations c ON c.thread=m.thread
             WHERE m.id>? AND m.status IS NULL AND instr(m.body,?)>0
               AND json_extract(c.peer_json,'$.client')='内网通'
               AND NOT EXISTS(SELECT 1 FROM attachments a WHERE a.message_id=m.id)
               AND NOT EXISTS(SELECT 1 FROM message_context x WHERE x.id=m.id)
             ORDER BY m.id LIMIT 100",
        )
        .bind(after)
        .bind(TEXT)
        .fetch_all(&mut *db)
        .await?;
        if rows.is_empty() {
            return Ok(());
        }
        for (id, raw) in rows {
            record(db, id, &raw).await?;
            after = id;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_the_complete_trailing_signature_is_hidden() {
        for gap in ["", "\n", "\r\n", " "] {
            let raw = format!("你好\n1{TEXT}{gap}{LINK}\r\n");
            assert_eq!(visible_body(&raw), Some("你好\n1"));
        }
        for raw in [
            format!("原网址 {LINK}"),
            format!("请确认{TEXT}"),
            format!("{TEXT}{LINK}"),
            format!("给你看{TEXT}{LINK}，别点"),
            format!("例子{TEXT}{LINK}?other"),
            format!("1{TEXT}http://example.org/feige.htm"),
            format!("1-我在用内网通，比飞鸽改进了很多，你看看。{LINK}"),
        ] {
            assert_eq!(visible_body(&raw), None);
        }
    }
}
