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
pub async fn post_room(
    state: State<'_, Connection>,
    db: State<'_, History>,
    room: Target,
    text: String,
    reply: Option<i64>,
    mentions: Vec<String>,
) -> Result<(), String> {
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
    node(&state).await?.post(post, None).await.map_err(err)
}

#[tauri::command]
pub async fn recall_message(
    state: State<'_, Connection>,
    db: State<'_, History>,
    key: String,
    id: i64,
) -> Result<(), String> {
    let message = db.get_message(&key, id).await.map_err(err)?;
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64;
    if message.status.is_none()
        || message.recalled
        || message.transfer.is_some()
        || now - message.at >= 120_000
    {
        return Err("只能撤回两分钟内自己发送的文字".into());
    }
    let (room, target, peers) = if let Some(d) = message.details {
        let room = key.strip_prefix("room:").ok_or("会话不匹配")?.to_owned();
        (
            Some(room),
            d.id,
            d.deliveries
                .into_iter()
                .filter(|d| d.status != "offline" && d.status != "failed")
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
        .map_err(err)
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
    let mut reports = vec![];
    for p in peers {
        let mut report = Report {
            sent: 0,
            failures: vec![],
        };
        if !text.trim().is_empty() {
            match handle
                .send_checked(p.addr, p.user.clone(), p.host.clone(), text.clone())
                .await
            {
                Ok(()) => report.sent += 1,
                Err(e) => report.failures.push(err(e)),
            }
        }
        for file in &files {
            match file
                .send(&handle, p.addr, p.user.clone(), p.host.clone(), None)
                .await
            {
                Ok(()) => report.sent += 1,
                Err(e) => report.failures.push(e),
            }
        }
        reports.push(report);
    }
    Ok(reports)
}
