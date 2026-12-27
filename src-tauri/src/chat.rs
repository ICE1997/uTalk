use crate::{
    Connection,
    dialogs::{Picker, pick},
    node,
};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use tauri::{AppHandle, State, Window};
use utalk_core::{Charset, Peer, Quote};
use utalk_storage::{
    Change, History, Hit, Message, Page, Search,
    journal::{ECHO_KEY, peer_key},
};

fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}

#[tauri::command]
pub async fn search_messages(db: State<'_, History>, filter: Search) -> Result<Vec<Hit>, String> {
    db.search(filter).await.map_err(err)
}
#[tauri::command]
pub async fn history_day(
    db: State<'_, History>,
    key: String,
    start: i64,
    end: i64,
) -> Result<serde_json::Value, String> {
    let (first, count, previous, next) = db.history_day(&key, start, end).await.map_err(err)?;
    Ok(serde_json::json!({"first":first,"count":count,"previous":previous,"next":next}))
}
#[tauri::command]
pub async fn history_after(
    db: State<'_, History>,
    key: String,
    after: i64,
) -> Result<Page, String> {
    db.history_after(&key, after).await.map_err(err)
}
#[tauri::command]
pub async fn around_message(db: State<'_, History>, key: String, id: i64) -> Result<Page, String> {
    db.around(&key, id).await.map_err(err)
}
#[tauri::command]
pub async fn muted_threads(db: State<'_, History>) -> Result<Vec<String>, String> {
    db.muted().await.map_err(err)
}
#[tauri::command]
pub async fn manage_messages(
    _app: AppHandle,
    bridge: State<'_, crate::mcp::Bridge>,
    key: String,
    change: Change,
) -> Result<(), String> {
    bridge.change_messages(&key, change).await?;
    #[cfg(windows)]
    crate::tray::refresh(&_app, false).await;
    Ok(())
}
#[tauri::command]
pub fn can_encode(text: String, charset: Charset) -> bool {
    utalk_core::encodable(&text, charset)
}

#[tauri::command]
pub async fn reply_message(
    state: State<'_, Connection>,
    db: State<'_, History>,
    key: String,
    peer: Peer,
    id: i64,
    text: String,
) -> Result<(), String> {
    let handle = {
        let slot = state.lock().await;
        let s = slot.session.as_ref().ok_or("已断开连接")?;
        let expected = if let Some(bot) = &s.echo {
            if peer.addr != bot.addr() {
                return Err("联系人不匹配".into());
            }
            ECHO_KEY.to_owned()
        } else {
            peer_key(&peer).map_err(err)?
        };
        if expected != key {
            return Err("引用与会话不匹配".into());
        }
        s.node.clone()
    };
    let quote = quote_for(&db, &key, id).await?;
    handle.text_for(&peer, text, Some(quote)).await.map_err(err)
}

pub(crate) async fn quote_for(db: &History, key: &str, id: i64) -> Result<Quote, String> {
    let original = db.get_message(key, id).await.map_err(err)?;
    if original.recalled {
        return Err("原消息已撤回".into());
    }
    Ok(Quote {
        packet: original.packet.parse().map_err(err)?,
        mine: original.status.is_some(),
        excerpt: Quote::excerpt(&original.text),
        local: Some(id),
    })
}

#[derive(Deserialize)]
pub struct ForwardSource {
    key: String,
    ids: Vec<i64>,
}
impl ForwardSource {
    pub async fn check(self, db: &History) -> Result<(), String> {
        if self.ids.is_empty() || self.ids.len() > 20 {
            return Err("请选择 1–20 条消息".into());
        }
        for id in self.ids {
            if db.get_message(&self.key, id).await.map_err(err)?.recalled {
                return Err("原消息已撤回".into());
            }
        }
        Ok(())
    }
}

#[tauri::command]
pub async fn forward_file(
    state: State<'_, Connection>,
    db: State<'_, History>,
    key: String,
    id: i64,
    peer: Peer,
    room: Option<crate::rooms::Target>,
) -> Result<(), String> {
    let handle = node(&state).await?;
    let message = db.get_message(&key, id).await.map_err(err)?;
    if message.recalled {
        return Err("原消息已撤回".into());
    }
    let item = message.transfer.ok_or("没有可转发的文件")?;
    let path = crate::files::saved(&db, &item.uid, false).await?;
    if item.outgoing
        && std::fs::metadata(&path)
            .and_then(|m| m.modified())
            .map_err(err)?
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs()
            != item.file.modified
    {
        return Err("原文件已变化，请重新选择".into());
    }
    if let Some(room) = room {
        if !item.file.image && room.id.starts_with("nwt:") {
            let checked = utalk_core::CheckedOffer::inspect(&path)
                .await
                .map_err(err)?;
            if checked.folder().is_some() {
                return Err("原文件已变化，请重新选择".into());
            }
            return checked
                .plan_group(&handle, room.post(), false, false)
                .await
                .map_err(err);
        }
        return handle
            .post(room.post(), Some((path, item.file.image)))
            .await
            .map_err(err);
    }
    handle
        .offer_for(&peer, path, item.file.image)
        .await
        .map_err(err)
}

#[derive(Deserialize)]
pub struct Export {
    key: String,
    name: String,
    from: i64,
    until: i64,
    through: i64,
    html: bool,
    offset: i32,
}
#[derive(Serialize)]
pub struct Exported {
    path: PathBuf,
    count: usize,
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}
fn render(m: &Message, options: &Export) -> String {
    let time = time::OffsetDateTime::from_unix_timestamp(
        m.at.div_euclid(1000) + i64::from(options.offset) * 60,
    )
    .unwrap_or(time::OffsetDateTime::UNIX_EPOCH);
    let stamp = format!(
        "{} {:02}:{:02}:{:02}",
        time.date(),
        time.hour(),
        time.minute(),
        time.second()
    );
    let author = if m.status.is_some() {
        "我"
    } else {
        m.details
            .as_ref()
            .map_or(options.name.as_str(), |d| d.author.nick.as_str())
    };
    let mut body = String::new();
    if let Some(q) = &m.quote {
        body.push_str(&format!(
            "> {}{}\n",
            m.details
                .as_ref()
                .and_then(|d| d.reply.as_ref())
                .map(|r| format!("{} · ", r.name))
                .unwrap_or_default(),
            q.excerpt
        ));
    }
    body.push_str(&m.text);
    if options.html {
        format!(
            "<article><small>{stamp} · {}</small><p>{}</p></article>\n",
            escape(author),
            escape(&body)
        )
    } else {
        format!(
            "{stamp}  {author}\r\n{}\r\n\r\n",
            body.replace("\r\n", "\n").replace('\n', "\r\n")
        )
    }
}

#[tauri::command]
pub async fn export_chat(
    window: Window,
    db: State<'_, History>,
    options: Export,
) -> Result<Option<Exported>, String> {
    if options.from >= options.until || options.offset.abs_diff(0) > 14 * 60 {
        return Err("日期范围无效".into());
    }
    let ext = if options.html { "html" } else { "txt" };
    let Some(path) = pick(&window, Picker::Save(format!("uTalk-聊天记录.{ext}")))
        .await?
        .pop()
    else {
        return Ok(None);
    };
    if !path
        .extension()
        .is_some_and(|s| s.eq_ignore_ascii_case(ext))
    {
        return Err(format!("文件名应以 .{ext} 结尾"));
    }
    write_export(&db, &options, path).await.map(Some)
}
async fn write_export(db: &History, options: &Export, path: PathBuf) -> Result<Exported, String> {
    use tokio::io::AsyncWriteExt;
    let (file, tmp) = tempfile::NamedTempFile::new_in(path.parent().ok_or("目录无效")?)
        .map_err(err)?
        .into_parts();
    let mut writer = tokio::io::BufWriter::new(tokio::fs::File::from_std(file));
    let title = format!("与 {} 的聊天记录", options.name);
    let header = if options.html {
        format!(
            "<!doctype html><html lang=\"zh-CN\"><meta charset=\"utf-8\"><title>uTalk</title><style>body{{font:16px/1.7 system-ui;max-width:46rem;margin:3rem auto;padding:1rem;overflow-wrap:anywhere}}small{{color:#136252}}article{{border-bottom:1px solid #ddd;margin:1rem 0}}p{{white-space:pre-wrap}}</style><h1>{}</h1>\n",
            escape(&title)
        )
    } else {
        format!("\u{feff}{title}\r\n\r\n")
    };
    writer.write_all(header.as_bytes()).await.map_err(err)?;
    let (mut count, mut after) = (0, 0);
    loop {
        let rows = db
            .export_page(
                &options.key,
                options.from,
                options.until,
                after,
                options.through,
            )
            .await
            .map_err(err)?;
        if rows.is_empty() {
            break;
        }
        for m in rows {
            writer
                .write_all(render(&m, options).as_bytes())
                .await
                .map_err(err)?;
            after = m.id;
            count += 1;
        }
    }
    if count == 0 {
        return Err("所选时间范围没有消息".into());
    }
    if options.html {
        writer.write_all(b"</html>").await.map_err(err)?;
    }
    writer.flush().await.map_err(err)?;
    writer.get_ref().sync_all().await.map_err(err)?;
    drop(writer);
    let name = path
        .file_name()
        .and_then(|s| s.to_str())
        .ok_or("文件名无效")?;
    let path = utalk_core::publish_download(tmp, name).map_err(err)?;
    Ok(Exported { path, count })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn export_pages_respect_snapshot_and_never_overwrite() {
        use utalk_core::{Client, Event};
        use utalk_storage::{PAGE_SIZE, journal::Journal};

        let dir = tempfile::tempdir().unwrap();
        let db = History::open(&dir.path().join("export.sqlite3"))
            .await
            .unwrap();
        let addr = "127.0.0.1:4567".parse().unwrap();
        let mut journal = Journal::new(db.clone(), Some(addr));
        let peer = Peer {
            addr,
            user: "user".into(),
            host: "pc".into(),
            nick: "用户".into(),
            group: String::new(),
            client: Client::IpMsg,
            charset: Charset::Utf8,
            replies: true,
            folders: false,
            resume: false,
            node: None,
            fingerprint: None,
            changed: false,
            discovery_only: false,
            nwt_uid: None,
            native_profile: false,
            native_info: Default::default(),
            native_chat: false,
            native_file_port: None,
            nwt_thread: false,
            clipboard: true,
        };
        journal.push(Event::Online { peer }).await.unwrap();
        let through = PAGE_SIZE + 5;
        for id in 1..=through as u64 + 1 {
            journal
                .push(Event::Incoming {
                    segment: 0,
                    document: None,
                    addr,
                    id,
                    text: format!("记录 <script> [{id}]"),
                })
                .await
                .unwrap();
        }
        let mut opt = Export {
            key: ECHO_KEY.to_owned(),
            name: "<用户>".into(),
            from: 0,
            until: i64::MAX,
            through,
            html: true,
            offset: 480,
        };
        let path = dir.path().join("记录.html");
        std::fs::write(&path, "existing").unwrap();
        let result = write_export(&db, &opt, path.clone()).await.unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "existing");
        assert_ne!(result.path, path);
        assert_eq!(result.count as i64, through);
        let html = std::fs::read_to_string(result.path).unwrap();
        assert!(html.contains("&lt;用户&gt;") && !html.contains("<script>"));
        assert!(html.contains(&format!("&lt;script&gt; [{through}]")));
        assert!(!html.contains(&format!("[{}]", through + 1)));
        opt.html = false;
        let txt = write_export(&db, &opt, dir.path().join("记录.txt"))
            .await
            .unwrap();
        let content = std::fs::read_to_string(txt.path).unwrap();
        assert!(content.contains("记录 <script> [1]"));
        assert_eq!(content.matches("记录 <script>").count(), result.count);
        opt.until = 1;
        let empty = dir.path().join("空.txt");
        assert!(write_export(&db, &opt, empty.clone()).await.is_err());
        assert!(!empty.exists());
        db.close().await;
    }

    #[test]
    fn html_does_not_execute_messages_or_peer_names() {
        let opt = Export {
            key: "k".into(),
            name: "<img>".into(),
            from: 0,
            until: i64::MAX,
            through: 10,
            html: true,
            offset: 480,
        };
        let m = Message {
            device: None,
            document_id: None,
            details: None,
            recalled: false,
            id: 3,
            packet: "1".into(),
            text: "<script>\n&".into(),
            original_text: None,
            status: None,
            quote: None,
            transfer: None,
            at: 0,
            starred: false,
        };
        let body = render(&m, &opt);
        assert!(
            body.contains("08:00:00")
                && body.contains("&lt;img&gt;")
                && body.contains("&lt;script&gt;\n&amp;")
        );
    }
}
