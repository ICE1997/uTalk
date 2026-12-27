use crate::{Connection, node};
use serde::{Deserialize, Serialize};
use tauri::State;
use utalk_core::{
    Peer, Quote,
    rooms::{self, Edit, Post, Seat, Snippet},
};
use utalk_storage::History;

pub(crate) const BOT: &str = "00000000000000000000000000000001";
#[derive(Clone, Deserialize)]
pub(crate) struct Target {
    pub id: String,
    pub version: u32,
}
impl Target {
    pub fn post(self) -> Post {
        Post {
            room: self.id,
            version: self.version,
            id: rooms::new_id(),
            text: String::new(),
            reply: None,
            mentions: vec![],
        }
    }
}
fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}
#[tauri::command]
pub async fn room_list(db: State<'_, History>) -> Result<Vec<Seat>, String> {
    Ok(db.book().await.map_err(err)?.seats.into_values().collect())
}

#[tauri::command]
pub async fn edit_room(state: State<'_, Connection>, edit: Edit) -> Result<(), String> {
    node(&state).await?.edit_room(edit).await.map_err(err)
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn post_room(
    state: State<'_, Connection>,
    db: State<'_, History>,
    room: Target,
    text: String,
    reply: Option<i64>,
    mentions: Vec<String>,
    source: Option<crate::chat::ForwardSource>,
    automatic: Option<bool>,
) -> Result<(), String> {
    let forwarded = source.is_some();
    if let Some(source) = source {
        source.check(&db).await?;
    }
    let post = compose_post(&db, room, text, reply, mentions).await?;
    let h = node(&state).await?;
    if forwarded {
        h.post(post, None).await.map_err(err)
    } else {
        h.post_room_text(post, automatic.unwrap_or(false))
            .await
            .map_err(err)
    }
}

pub(crate) async fn compose_post(
    db: &History,
    room: Target,
    text: String,
    reply: Option<i64>,
    mentions: Vec<String>,
) -> Result<Post, String> {
    let mut post = room.post();
    post.text = text;
    post.mentions = mentions;
    if let Some(id) = reply {
        let m = db
            .get_message(&format!("room:{}", post.room), id)
            .await
            .map_err(err)?;
        let d = m
            .details
            .filter(|_| !m.recalled)
            .ok_or("原消息已撤回或不可用")?;
        post.reply = Some(Snippet {
            id: d.id,
            author: d.author.id,
            name: d.author.nick,
            excerpt: Quote::excerpt(&m.text),
        });
    }
    Ok(post)
}

#[tauri::command]
pub async fn recall_message(
    state: State<'_, Connection>,
    db: State<'_, History>,
    key: String,
    id: i64,
) -> Result<(), String> {
    // The owner task can accept a retry just before its receipt is journaled.
    // Do not omit that recipient from an immediate withdrawal.
    let _guard = if key.starts_with("room:") {
        let guard = crate::room_text::handoff(id).await;
        if db.room_text_submitting(id).await.map_err(err)? {
            return Err("群文字正在提交，请稍后再撤回".into());
        }
        Some(guard)
    } else {
        None
    };
    let message = db.get_message(&key, id).await.map_err(err)?;
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64;
    if message.status.is_none()
        || message.recalled
        || message.transfer.as_ref().is_some_and(|t| {
            let target = if key.starts_with("room:nwt:") {
                message
                    .details
                    .as_ref()
                    .map(|d| d.document.as_ref().unwrap_or(&d.id).as_str())
            } else if message.details.is_none() && t.file.image && !t.folder {
                message
                    .device
                    .as_deref()
                    .and_then(|d| d.strip_prefix("nwt:"))
                    .and_then(|d| d.split_once(':'))
                    .map(|(_, doc)| doc)
            } else {
                None
            };
            target.is_none() || t.classic_document.as_deref() != target
        })
        || now - message.at >= 120_000
    {
        return Err("只能撤回两分钟内自己发送的文字、原生图片或原生群附件".into());
    }
    if message.details.is_none()
        && let Some((uid, doc)) = message
            .device
            .as_deref()
            .and_then(|k| k.strip_prefix("nwt:"))
            .and_then(|key| key.split_once(':'))
    {
        let addr = db.classic_endpoint(&key, uid).await.map_err(err)?;
        return node(&state)
            .await?
            .recall_native(addr, uid.to_owned(), doc.to_owned())
            .await
            .map_err(err);
    }
    let (room, target, peers) = if let Some(d) = message.details {
        let room = key.strip_prefix("room:").ok_or("会话不匹配")?.to_owned();
        (
            Some(room),
            d.document.unwrap_or(d.id),
            d.deliveries
                .into_iter()
                .filter(|d| d.status != "offline")
                .map(|d| d.member.id)
                .collect(),
        )
    } else {
        (
            None,
            message.packet,
            vec![message.device.ok_or("原客户端不支持撤回")?],
        )
    };
    node(&state)
        .await?
        .recall(room, target, peers)
        .await
        .map_err(err)?;
    if key.starts_with("room:") {
        db.stop_room_text(&key, id).await.map_err(err)?;
    }
    Ok(())
}

#[derive(Serialize)]
pub struct Report {
    pub sent: usize,
    pub failures: Vec<String>,
}
#[tauri::command]
pub async fn send_batch(
    state: State<'_, Connection>,
    peers: Vec<Peer>,
    text: String,
    tokens: Vec<String>,
) -> Result<Vec<Report>, String> {
    if !tokens.is_empty()
        && peers
            .iter()
            .any(|p| p.discovery_only && p.native_file_port.is_none())
    {
        return Err("所选联系人中有人未提供文件传输，请移除文件或仅选择可传文件的联系人".into());
    }
    if peers.is_empty()
        || peers.len() > 32
        || (tokens.is_empty() && text.trim().is_empty())
        || peers
            .iter()
            .enumerate()
            .any(|(i, p)| p.addr.port() == 0 || peers[..i].iter().any(|a| a.addr == p.addr))
    {
        return Err("请选择 1 至 32 位不同的在线联系人并填写发送内容".into());
    }
    let (handle, files) = {
        let mut slot = state.lock().await;
        let session = slot.session.as_mut().ok_or("已断开连接")?;
        let files = if tokens.is_empty() {
            vec![]
        } else {
            crate::selection::take_selected(&mut session.picked, &tokens)?
        };
        (session.node.clone(), files)
    };
    Ok(distribute(&handle, &files, peers, text).await)
}

async fn distribute(
    handle: &utalk_core::Handle,
    files: &[crate::selection::Picked],
    peers: Vec<Peer>,
    text: String,
) -> Vec<Report> {
    let mut reports = vec![];
    for p in peers {
        let handle = &handle.expecting(p.fingerprint.clone());
        let mut report = Report {
            sent: 0,
            failures: vec![],
        };
        if !text.trim().is_empty() {
            match utalk_service::routing::DirectText::new(&p, text.clone(), None)
                .submit(handle)
                .await
            {
                Ok(()) => report.sent += 1,
                Err(e) => report.failures.push(err(e)),
            }
        }
        for file in files {
            match file.send(handle, &p, None, false).await {
                Ok(()) => report.sent += 1,
                Err(e) => report.failures.push(e),
            }
        }
        reports.push(report);
    }
    reports
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::{
        net::UdpSocket,
        sync::mpsc,
        time::{Duration, timeout},
    };
    use utalk_core::{Config, Event, start_with_files};
    #[tokio::test]
    async fn mixed_batch_keeps_each_recipient_private_and_continues_after_encoding_errors() {
        timeout(Duration::from_secs(6), async {
            let (tx, mut rx) = mpsc::unbounded_channel();
            let node = start_with_files(Config::local("群发端".into()), move |e| {
                let _ = tx.send(e);
            })
            .await
            .unwrap();
            let old = UdpSocket::bind("127.0.0.1:0").await.unwrap();
            old.send_to(b"1@shiyeline:15:old:pc:3:legacy\0g\0", node.addr())
                .await
                .unwrap();
            let (tx, mut inbox) = mpsc::unbounded_channel();
            let mut cfg = Config::local("新端".into());
            cfg.targets.push(node.addr());
            let other = rooms::start(
                cfg,
                rooms::Book {
                    me: rooms::new_id(),
                    ..Default::default()
                },
                move |e| {
                    let _ = tx.send(e);
                },
            )
            .await
            .unwrap();
            other.discover().await.unwrap();
            let mut peers = vec![];
            while peers.len() < 2 {
                if let Event::Online { peer } = rx.recv().await.unwrap() {
                    peers.push(peer);
                }
            }
            peers.sort_by_key(|p| p.node.is_some());
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("report.txt");
            std::fs::write(&path, b"test").unwrap();
            let files = crate::selection::inspect(vec![path]).await.unwrap();
            let reports = distribute(&node, &files, peers.clone(), "notice".into()).await;
            assert!(reports.iter().all(|r| r.sent == 2 && r.failures.is_empty()));
            let mut buf = [0; 8192];
            let n = old.recv(&mut buf).await.unwrap();
            assert!(buf[..n].ends_with(b":notice\0"));
            assert_eq!(buf[..n].iter().filter(|b| **b == 0).count(), 1);
            let n = old.recv(&mut buf).await.unwrap();
            let offer = String::from_utf8_lossy(&buf[..n]);
            assert!(
                offer.contains(":report.txt:")
                    && !offer.contains("UT8:")
                    && !offer.contains(&other.addr().to_string())
            );
            let reports = distribute(&node, &[], peers, "🙂".into()).await;
            assert_eq!(reports[0].failures.len(), 1);
            assert_eq!(reports[1].sent, 1);
            let mut received = vec![];
            let mut offered = false;
            while received.len() < 2 || !offered {
                match inbox.recv().await.unwrap() {
                    Event::Incoming { text, .. } => received.push(text),
                    Event::Transfer { item } => offered = item.file.name == "report.txt",
                    _ => {}
                }
            }
            assert_eq!(received, ["notice", "🙂"]);
            node.stop().await.unwrap();
            other.stop().await.unwrap();
        })
        .await
        .unwrap()
    }
}
