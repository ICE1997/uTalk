use crate::error::{CommandError, CommandResult};
use crate::{
    Connection,
    dialogs::{Picker, pick},
    node,
};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use tauri::{AppHandle, State, Window};
use utalk_core::{Charset, Peer};
use utalk_service::attachments;
pub(crate) use utalk_service::compose::ForwardSource;
use utalk_storage::{
    Change, History, Message, Page, Search, SearchPage,
    journal::{ECHO_KEY, peer_key},
};

#[tauri::command]
pub(super) async fn send_message(
    state: State<'_, Connection>,
    db: State<'_, History>,
    source: Option<ForwardSource>,
    peer: utalk_core::Peer,
    text: String,
) -> CommandResult<()> {
    let forwarding = source.is_some();
    if let Some(origin) = source {
        origin.check(&db).await.map_err(CommandError::from)?;
    }
    send_direct(&state, &peer, None, text, forwarding).await
}

// Use the same handoff for live text, replies and the reconnect drain.
// A forwarded source stays an online-only operation.
async fn send_direct(
    state: &Connection,
    peer: &Peer,
    reply: Option<(String, i64)>,
    text: String,
    forwarding: bool,
) -> CommandResult<()> {
    let (key, delivery) = {
        let slot = state.lock().await;
        let session = slot
            .session
            .as_ref()
            .ok_or_else(|| CommandError::offline("已断开连接"))?;
        let key = if let Some(bot) = session.echo() {
            if peer.addr != bot.addr() {
                return Err(CommandError::invalid("联系人不匹配"));
            }
            ECHO_KEY.to_owned()
        } else {
            peer_key(peer).map_err(CommandError::from)?
        };
        (key, session.delivery().clone())
    };
    if reply.as_ref().is_some_and(|(source, _)| source != &key) {
        return Err(CommandError::invalid("引用与会话不匹配"));
    }
    delivery
        .send_direct(&key, peer, text, reply.map(|(_, id)| id), !forwarding)
        .await
        .map_err(CommandError::from)
}

/// The user is typing to a direct 内网通 contact. Rate-limited by the engine.
#[tauri::command]
pub async fn native_typing(state: State<'_, Connection>, peer: Peer) -> CommandResult<()> {
    let uid = peer
        .nwt_uid
        .clone()
        .filter(|_| peer.native_chat)
        .ok_or_else(|| CommandError::invalid("联系人不支持"))?;
    node(&state)
        .await?
        .native_typing(peer.addr, uid)
        .await
        .map_err(CommandError::from)
}

#[tauri::command]
pub async fn search_messages(db: State<'_, History>, filter: Search) -> CommandResult<SearchPage> {
    db.search_page(filter).await.map_err(CommandError::from)
}
#[tauri::command]
pub async fn history_day(
    db: State<'_, History>,
    key: String,
    start: i64,
    end: i64,
) -> CommandResult<serde_json::Value> {
    let (first, count, previous, next) = db
        .history_day(&key, start, end)
        .await
        .map_err(CommandError::from)?;
    Ok(serde_json::json!({"first":first,"count":count,"previous":previous,"next":next}))
}
#[tauri::command]
pub async fn history_after(db: State<'_, History>, key: String, after: i64) -> CommandResult<Page> {
    db.history_after(&key, after)
        .await
        .map_err(CommandError::from)
}
#[tauri::command]
pub async fn around_message(db: State<'_, History>, key: String, id: i64) -> CommandResult<Page> {
    db.around(&key, id).await.map_err(CommandError::from)
}
#[tauri::command]
pub async fn muted_threads(db: State<'_, History>) -> CommandResult<Vec<String>> {
    db.muted().await.map_err(CommandError::from)
}
#[tauri::command]
pub async fn manage_messages(
    _app: AppHandle,
    bridge: State<'_, crate::mcp::Bridge>,
    key: String,
    change: Change,
) -> CommandResult<()> {
    let removed = matches!(change, Change::Clear { .. } | Change::Delete { .. });
    let mut destinations = bridge.change_messages(&key, change).await?;
    if removed && !key.starts_with("room:") && !destinations.contains(&key) {
        destinations.push(key);
    }
    for target in destinations {
        crate::outbox::queue_changed(&_app, &target).await;
    }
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
    key: String,
    peer: Peer,
    id: i64,
    text: String,
) -> CommandResult<()> {
    send_direct(&state, &peer, Some((key, id)), text, false).await
}

#[tauri::command]
pub async fn forward_file(
    handoffs: State<'_, utalk_service::Handoffs>,
    state: State<'_, Connection>,
    db: State<'_, History>,
    key: String,
    id: i64,
    peer: Peer,
    room: Option<crate::rooms::Target>,
) -> CommandResult<()> {
    let handle = node(&state).await?;
    attachments::forward(&handoffs, &db, &handle, &key, id, &peer, room.as_ref())
        .await
        .map_err(CommandError::from)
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
    body.push_str(&utalk_domain::faces::flatten(&m.text));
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
) -> CommandResult<Option<Exported>> {
    if options.from >= options.until || options.offset.abs_diff(0) > 14 * 60 {
        return Err(CommandError::invalid("日期范围无效"));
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
        return Err(CommandError::invalid(format!("文件名应以 .{ext} 结尾")));
    }
    write_export(&db, &options, path).await.map(Some)
}
async fn write_export(db: &History, options: &Export, path: PathBuf) -> CommandResult<Exported> {
    use tokio::io::AsyncWriteExt;
    let (file, tmp) = tempfile::NamedTempFile::new_in(
        path.parent()
            .ok_or_else(|| CommandError::invalid("目录无效"))?,
    )
    .map_err(CommandError::from)?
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
    writer
        .write_all(header.as_bytes())
        .await
        .map_err(CommandError::from)?;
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
            .map_err(CommandError::from)?;
        if rows.is_empty() {
            break;
        }
        for m in rows {
            writer
                .write_all(render(&m, options).as_bytes())
                .await
                .map_err(CommandError::from)?;
            after = m.id;
            count += 1;
        }
    }
    if count == 0 {
        return Err(CommandError::not_found("所选时间范围没有消息"));
    }
    if options.html {
        writer
            .write_all(b"</html>")
            .await
            .map_err(CommandError::from)?;
    }
    writer.flush().await.map_err(CommandError::from)?;
    writer
        .get_ref()
        .sync_all()
        .await
        .map_err(CommandError::from)?;
    drop(writer);
    let name = path
        .file_name()
        .and_then(|s| s.to_str())
        .ok_or_else(|| CommandError::invalid("文件名无效"))?;
    let path = utalk_core::publish_download(tmp, name).map_err(CommandError::from)?;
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
            reverse: false,
            room_folders: false,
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
