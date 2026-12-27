//! Submit the editor document in order through the existing protocol transports.
//! Only the acknowledged prefix is removed from the local composer. This is a
//! submission cursor, not a guarantee of remote delivery.
use crate::{
    Connection, chat, files,
    rooms::{self, Target},
    selection::{Picked, remember, take_selected},
};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, State};
use utalk_core::{Handle, Peer};
use utalk_storage::{
    History,
    journal::{ECHO_KEY, peer_key},
};

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub(crate) enum Part {
    Text {
        text: String,
        #[serde(default)]
        mentions: Vec<String>,
    },
    Image {
        data: String,
    },
    MemberFile {
        token: String,
        #[serde(default)]
        automatic: bool,
    },
    File {
        token: String,
        #[serde(default)]
        picture: bool,
    },
}
#[derive(Deserialize)]
pub(crate) struct Composition {
    pub key: String,
    pub peer: Peer,
    pub room: Option<Target>,
    pub reply: Option<i64>,
    pub parts: Vec<Part>,
}
#[derive(Serialize)]
pub(crate) struct Report {
    pub submitted: usize,
    pub error: Option<String>,
}

fn validate(parts: &[Part], reply: Option<i64>) -> Result<Vec<String>, String> {
    if parts.is_empty() || parts.len() > 65 {
        return Err("消息已空或分段太多".into());
    }
    let mut tokens = vec![];
    let mut images = 0;
    let mut total = 0;
    let mut has_text = false;
    for part in parts {
        match part {
            Part::Text { text, mentions } => {
                if text.trim().is_empty() || text.chars().count() > 4096 || mentions.len() > 32 {
                    return Err("请检查每段文字，最多 4096 个字符".into());
                }
                has_text = true;
            }
            Part::File { token, .. } | Part::MemberFile { token, .. } => tokens.push(token.clone()),
            Part::Image { data } => {
                images += 1;
                total += data.len();
                if total > 64 * 1024 * 1024 {
                    return Err("粘贴图片合计过大，请分批发送".into());
                }
                files::decode_image(data)?;
            }
        }
    }
    if tokens.len() + images > 32 {
        return Err("每批最多 32 个附件".into());
    }
    if reply.is_some() && !has_text {
        return Err("引用消息时请填写回复文字".into());
    }
    Ok(tokens)
}

// A file2 card hides other elements in Classic. Delimit a run at every
// ordinary file/folder, and before the seventeenth inline image.
fn rich_run(parts: &[Part]) -> usize {
    let mut images = 0;
    let mut len = 0;
    for p in parts.iter().take(33) {
        match p {
            Part::File { picture: false, .. } | Part::MemberFile { .. } => break,
            Part::Text { .. } => (),
            _ if images == 16 => break,
            _ => images += 1,
        }
        len += 1;
    }
    if images == 0 { 0 } else { len }
}

impl Composition {
    async fn submit(
        &self,
        app: &AppHandle,
        db: &History,
        handle: &Handle,
        selected: &mut std::collections::VecDeque<Picked>,
    ) -> Report {
        let mut reply = self.reply;
        let mut i = 0;
        while i < self.parts.len() {
            let part = &self.parts[i];
            let run = if self.room.as_ref().is_some_and(|r| r.id.starts_with("nwt:"))
                || (self.room.is_none()
                    && self.peer.native_chat
                    && self.peer.native_file_port.is_some()
                    && self.peer.fingerprint.is_none())
            {
                rich_run(&self.parts[i..])
            } else {
                0
            };
            let result = if run > 1 {
                let chunk = &self.parts[i..i + run];
                let quote = if chunk.iter().any(|p| matches!(p, Part::Text { .. })) {
                    reply.take()
                } else {
                    None
                };
                self.rich(app, db, handle, chunk, quote, selected).await
            } else {
                match part {
                    Part::Text { text, mentions } => {
                        self.text(db, handle, text, mentions, reply.take()).await
                    }
                    Part::Image { data } => match files::decode_image(data) {
                        Ok(bytes) => {
                            files::send_image(app, handle, &self.peer, &bytes, self.room.clone())
                                .await
                        }
                        Err(e) => Err(e),
                    },
                    Part::File { .. } | Part::MemberFile { .. } => {
                        let file = selected.front().expect("validated selection");
                        let r = match (part, &self.room) {
                            (Part::MemberFile { automatic, .. }, Some(room)) => {
                                file.send_group(handle, room, true, *automatic).await
                            }
                            (Part::File { picture: false, .. }, Some(room))
                                if room.id.starts_with("nwt:") =>
                            {
                                file.send_group(handle, room, false, false).await
                            }
                            (Part::File { picture, .. }, _) => {
                                file.send(handle, &self.peer, self.room.as_ref(), *picture)
                                    .await
                            }
                            _ => Err("请选择原生群".into()),
                        };
                        if r.is_ok() {
                            selected.pop_front();
                        }
                        r
                    }
                }
            };
            if let Err(error) = result {
                return Report {
                    submitted: i,
                    error: Some(error),
                };
            }
            i += run.max(1);
        }
        Report {
            submitted: self.parts.len(),
            error: None,
        }
    }

    async fn rich(
        &self,
        app: &AppHandle,
        db: &History,
        handle: &Handle,
        chunk: &[Part],
        reply: Option<i64>,
        selected: &mut std::collections::VecDeque<Picked>,
    ) -> Result<(), String> {
        use utalk_core::rooms::Inline;
        let mut created = Vec::new();
        let mut used = 0;
        let result = async {
            let mut parts = Vec::with_capacity(chunk.len());
            for item in chunk {
                parts.push(match item {
                    Part::Text { text, mentions } => Inline::Text {
                        text: text.clone(),
                        mentions: mentions.clone(),
                    },
                    Part::MemberFile { .. } => return Err("逐人发送的文件不能合并到图文".into()),
                    Part::File { .. } => {
                        let p = selected
                            .get(used)
                            .ok_or("请重新选择图片")?
                            .picture_path()
                            .await?;
                        used += 1;
                        Inline::Image(p)
                    }
                    Part::Image { data } => {
                        let p = files::stage_png(app, &files::decode_image(data)?).await?;
                        created.push(p.clone());
                        Inline::Image(p)
                    }
                })
            }
            if let Some(room) = self.room.clone() {
                let post = rooms::compose_post(db, room, String::new(), reply, vec![]).await?;
                handle.post_rich(post, parts).await
            } else {
                let quote = if let Some(id) = reply {
                    Some(chat::quote_for(db, &self.key, id).await?)
                } else {
                    None
                };
                let device = self.peer.nwt_uid.clone().ok_or("内网通设备已离线")?;
                handle
                    .native_rich(self.peer.addr, device, parts, quote)
                    .await
            }
            .map_err(|e| e.to_string())
        }
        .await;
        if result.is_ok() {
            selected.drain(..used);
        } else {
            for p in created {
                let _ = tokio::fs::remove_file(p).await;
            }
        }
        result
    }

    async fn text(
        &self,
        db: &History,
        handle: &Handle,
        text: &str,
        mentions: &[String],
        reply: Option<i64>,
    ) -> Result<(), String> {
        if let Some(room) = &self.room {
            let post = rooms::compose_post(db, room.clone(), text.into(), reply, mentions.to_vec())
                .await?;
            handle.post(post, None).await
        } else {
            let quote = if let Some(id) = reply {
                Some(chat::quote_for(db, &self.key, id).await?)
            } else {
                None
            };
            handle.text_for(&self.peer, text.into(), quote).await
        }
        .map_err(|e| e.to_string())
    }
}

#[tauri::command]
pub(crate) async fn send_composition(
    app: AppHandle,
    state: State<'_, Connection>,
    db: State<'_, History>,
    draft: Composition,
) -> Result<Report, String> {
    let tokens = validate(&draft.parts, draft.reply)?;
    if draft
        .parts
        .iter()
        .any(|p| matches!(p, Part::MemberFile { .. }))
        && !draft
            .room
            .as_ref()
            .is_some_and(|r| r.id.starts_with("nwt:"))
    {
        return Err("逐人发送仅支持内网通原生群".into());
    }
    let (handle, mut selected) = {
        let mut slot = state.lock().await;
        let session = slot.session.as_mut().ok_or("已断开连接")?;
        let key = if let Some(room) = &draft.room {
            format!("room:{}", room.id)
        } else if let Some(bot) = &session.echo {
            if bot.addr() != draft.peer.addr {
                return Err("测试联系人不匹配".into());
            }
            ECHO_KEY.into()
        } else {
            peer_key(&draft.peer).map_err(|e| e.to_string())?
        };
        if draft.key != key || draft.peer.changed {
            return Err("收件人已变化，请重新确认".into());
        }
        let selected = if tokens.is_empty() {
            Vec::new()
        } else {
            take_selected(&mut session.picked, &tokens)?
        };
        (
            session.node.clone(),
            std::collections::VecDeque::from(selected),
        )
    };
    let result = async {
        for f in &selected {
            f.check().await?;
        }
        Ok(draft.submit(&app, &db, &handle, &mut selected).await)
    }
    .await;
    // Failed and unsubmitted selections are valid only for the original connection.
    if !selected.is_empty()
        && let Some(session) = state
            .lock()
            .await
            .session
            .as_mut()
            .filter(|s| s.node.same_session(&handle))
    {
        remember(&mut session.picked, selected.make_contiguous());
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ordered_parts_reject_empty_quotes_invalid_images_and_paths() {
        let data = serde_json::json!([
            {"kind":"text","text":"上文"},{"kind":"file","token":"b"},
            {"kind":"text","text":"下文"},{"kind":"file","token":"a"}
        ]);
        let parts = serde_json::from_value::<Vec<Part>>(data).unwrap();
        assert_eq!(validate(&parts, Some(2)).unwrap(), ["b", "a"]);
        assert_eq!(rich_run(&parts), 0);
        let mixed = serde_json::json!([{"kind":"text","text":"上文"},{"kind":"image","data":"png"},{"kind":"text","text":"下文"},{"kind":"file","token":"file"}]);
        assert_eq!(
            rich_run(&serde_json::from_value::<Vec<Part>>(mixed).unwrap()),
            3
        );
        let split: Vec<Part> = serde_json::from_value(serde_json::json!([
            {"kind":"file","token":"a","picture":true},
            {"kind":"memberFile","token":"b"},
            {"kind":"text","text":"下文"}
        ]))
        .unwrap();
        assert_eq!(rich_run(&split), 1);
        assert_eq!(rich_run(&split[1..]), 0);
        assert_eq!(validate(&split, None).unwrap(), ["a", "b"]);
        assert!(
            serde_json::from_value::<Part>(
                serde_json::json!({"kind":"memberFile","token":"b","picture":true})
            )
            .is_err()
        );
        assert!(validate(&parts[1..2], Some(2)).is_err());
        assert!(validate(&[Part::Image { data: "bad".into() }], None).is_err());
        assert!(
            serde_json::from_value::<Part>(
                serde_json::json!({"kind":"file","token":"a","path":"untrusted"})
            )
            .is_err()
        );
        assert!(
            validate(
                &(0..33)
                    .map(|i| Part::File {
                        token: i.to_string(),
                        picture: false
                    })
                    .collect::<Vec<_>>(),
                None
            )
            .is_err()
        );
    }
}
