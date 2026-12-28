//! Submit the editor document in order through the existing protocol transports.
//! Only the acknowledged prefix is removed from the local composer. This is a
//! submission cursor, not a guarantee of remote delivery.
use crate::error::{CommandError, CommandResult};
mod deferred;

use crate::{
    Connection, files,
    rooms::Target,
    selection::{Picked, remember, take_selected},
};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, State};
use utalk_core::{Handle, Peer};
use utalk_service::{compose::Body, outgoing::Share};
use utalk_storage::{
    History,
    journal::{ECHO_KEY, peer_key},
};

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub(crate) enum Part<Png = String> {
    Text {
        text: String,
        #[serde(default)]
        mentions: Vec<String>,
    },
    Image {
        data: Png,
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
pub(crate) struct Composition<Png = String> {
    pub key: String,
    pub peer: Peer,
    pub room: Option<Target>,
    pub reply: Option<i64>,
    pub parts: Vec<Part<Png>>,
}
#[derive(Serialize)]
pub(crate) struct Report {
    pub submitted: usize,
    pub error: Option<String>,
}

struct Prepared {
    tokens: Vec<String>,
    parts: Vec<Part<Vec<u8>>>,
}

// Drop each base64 string as it is decoded. Both the single-image and rich
// document paths receive only checked PNG bytes, and neither has to decode again.
fn validate(parts: Vec<Part>, reply: Option<i64>) -> CommandResult<Prepared> {
    if parts.is_empty() || parts.len() > 65 {
        return Err(CommandError::invalid("消息已空或分段太多"));
    }
    let mut tokens = vec![];
    let mut checked = Vec::with_capacity(parts.len());
    let mut images = 0;
    let mut total = 0;
    let mut has_text = false;
    for part in parts {
        checked.push(match part {
            Part::Text { text, mentions } => {
                if text.trim().is_empty() || text.chars().count() > 4096 || mentions.len() > 32 {
                    return Err(CommandError::invalid("请检查每段文字，最多 4096 个字符"));
                }
                has_text = true;
                Part::Text { text, mentions }
            }
            Part::File { token, picture } => {
                tokens.push(token.clone());
                Part::File { token, picture }
            }
            Part::MemberFile { token, automatic } => {
                tokens.push(token.clone());
                Part::MemberFile { token, automatic }
            }
            Part::Image { data } => {
                images += 1;
                total += data.len();
                if total > 64 * 1024 * 1024 {
                    return Err(CommandError::invalid("粘贴图片合计过大，请分批发送"));
                }
                Part::Image {
                    data: files::decode_image(&data)?,
                }
            }
        });
    }
    if tokens.len() + images > 32 {
        return Err(CommandError::invalid("每批最多 32 个附件"));
    }
    if reply.is_some() && !has_text {
        return Err(CommandError::invalid("引用消息时请填写回复文字"));
    }
    Ok(Prepared {
        tokens,
        parts: checked,
    })
}

// A file2 card hides other elements in Classic. Delimit a run at every
// ordinary file/folder, and before the seventeenth inline image.
fn rich_run<Png>(parts: &[Part<Png>]) -> usize {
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

impl Composition<Vec<u8>> {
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
                    Part::Text { text, mentions } => Body::Text {
                        text: text.clone(),
                        mentions: mentions.clone(),
                    }
                    .submit(
                        db,
                        handle,
                        &self.peer,
                        self.room.as_ref(),
                        &self.key,
                        reply.take(),
                    )
                    .await
                    .map_err(CommandError::from),
                    Part::Image { data } => {
                        files::send_image(app, handle, &self.peer, data, self.room.clone()).await
                    }
                    Part::File { .. } | Part::MemberFile { .. } => {
                        let file = selected.front().expect("validated selection");
                        let r = match (part, &self.room) {
                            (Part::MemberFile { automatic, .. }, Some(room)) => file
                                .source()
                                .send_group(
                                    handle,
                                    room,
                                    Share::Individual {
                                        automatic: *automatic,
                                    },
                                )
                                .await
                                .map_err(CommandError::from),
                            (Part::File { picture: false, .. }, Some(room))
                                if room.id.starts_with("nwt:") =>
                            {
                                file.source()
                                    .send_group(handle, room, Share::Card)
                                    .await
                                    .map_err(CommandError::from)
                            }
                            (Part::File { picture, .. }, _) => {
                                async {
                                    if *picture {
                                        file.picture_path().await?;
                                    }
                                    file.source()
                                        .send(handle, &self.peer, self.room.as_ref(), *picture)
                                        .await
                                        .map_err(CommandError::from)
                                }
                                .await
                            }
                            _ => Err(CommandError::invalid("请选择原生群")),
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
                    error: Some(error.into()),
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
        chunk: &[Part<Vec<u8>>],
        reply: Option<i64>,
        selected: &mut std::collections::VecDeque<Picked>,
    ) -> CommandResult<()> {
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
                    Part::MemberFile { .. } => {
                        return Err(CommandError::invalid("逐人发送的文件不能合并到图文"));
                    }
                    Part::File { .. } => {
                        let p = selected
                            .get(used)
                            .ok_or_else(|| CommandError::conflict("请重新选择图片"))?
                            .picture_path()
                            .await?;
                        used += 1;
                        Inline::Image(p)
                    }
                    Part::Image { data } => {
                        let p = files::stage_png(app, data).await?;
                        created.push(p.clone());
                        Inline::Image(p)
                    }
                })
            }
            Body::Rich(parts)
                .submit(db, handle, &self.peer, self.room.as_ref(), &self.key, reply)
                .await
                .map_err(CommandError::from)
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
}

#[tauri::command]
pub(crate) async fn send_composition(
    app: AppHandle,
    state: State<'_, Connection>,
    db: State<'_, History>,
    draft: Composition,
) -> CommandResult<Report> {
    submit_request(app, state, db, draft, false).await
}

#[tauri::command]
pub(crate) async fn enqueue_composition(
    app: AppHandle,
    state: State<'_, Connection>,
    db: State<'_, History>,
    draft: Composition,
) -> CommandResult<()> {
    if draft.room.is_some() {
        return Err(CommandError::invalid("仅单聊支持待发图文"));
    }
    submit_request(app, state, db, draft, true)
        .await
        .map(|_| ())
}

async fn submit_request(
    app: AppHandle,
    state: State<'_, Connection>,
    db: State<'_, History>,
    draft: Composition,
    defer: bool,
) -> CommandResult<Report> {
    let _turn = if draft.room.is_none() {
        Some(
            tauri::Manager::state::<utalk_service::Handoffs>(&app)
                .direct(&draft.key)
                .await,
        )
    } else {
        None
    };
    let Composition {
        parts,
        reply,
        key,
        peer,
        room,
    } = draft;
    let Prepared { tokens, parts } = if parts.iter().any(|p| matches!(p, Part::Image { .. })) {
        tokio::task::spawn_blocking(move || validate(parts, reply))
            .await
            .map_err(CommandError::from)??
    } else {
        validate(parts, reply)?
    };
    let draft = Composition {
        parts,
        reply,
        key,
        peer,
        room,
    };
    if draft
        .parts
        .iter()
        .any(|p| matches!(p, Part::MemberFile { .. }))
        && !draft
            .room
            .as_ref()
            .is_some_and(|r| r.id.starts_with("nwt:"))
    {
        return Err(CommandError::invalid("逐人发送仅支持内网通原生群"));
    }
    if defer
        || (draft.room.is_none()
            && db
                .has_pending(&draft.key)
                .await
                .map_err(CommandError::from)?)
    {
        return deferred::enqueue(&app, &state, &db, draft, tokens).await;
    }
    let (handle, mut selected) = {
        let mut slot = state.lock().await;
        let session = slot
            .session
            .as_mut()
            .ok_or_else(|| CommandError::offline("已断开连接"))?;
        let key = if let Some(room) = &draft.room {
            format!("room:{}", room.id)
        } else if let Some(bot) = session.echo() {
            if bot.addr() != draft.peer.addr {
                return Err(CommandError::invalid("测试联系人不匹配"));
            }
            ECHO_KEY.into()
        } else {
            peer_key(&draft.peer).map_err(CommandError::from)?
        };
        if draft.key != key || draft.peer.changed {
            return Err(CommandError::conflict("收件人已变化，请重新确认"));
        }
        let handle = session.node().clone();
        let selected = if tokens.is_empty() {
            Vec::new()
        } else {
            take_selected(&mut slot.picked, &tokens)?
        };
        (handle, std::collections::VecDeque::from(selected))
    };
    let result = async {
        for f in &selected {
            f.check().await?;
        }
        Ok(draft.submit(&app, &db, &handle, &mut selected).await)
    }
    .await;
    // The unsent tail still belongs to the draft, even after a reconnect.
    if !selected.is_empty() {
        remember(&mut state.lock().await.picked, selected.make_contiguous());
    }
    result
}

#[cfg(test)]
mod tests {
    use super::{Part, rich_run, validate};

    #[test]
    fn trusted_png_bytes_are_reused_in_order_and_never_accepted_from_ipc() {
        use base64::{Engine, engine::general_purpose::STANDARD};
        let icon = include_bytes!("../icons/icon.png");
        let prepared = validate(
            vec![
                Part::Text {
                    text: "caption".into(),
                    mentions: vec![],
                },
                Part::Image {
                    data: STANDARD.encode(icon),
                },
            ],
            None,
        )
        .unwrap();
        assert_eq!(rich_run(&prepared.parts), 2);
        assert!(matches!(&prepared.parts[1], Part::Image {data} if data.as_slice() == icon));
        assert!(
            serde_json::from_value::<Part>(serde_json::json!({"kind":"image","data":[1,2,3]}))
                .is_err()
        );
    }
    #[test]
    fn ordered_parts_reject_empty_quotes_invalid_images_and_paths() {
        let data = serde_json::json!([
            {"kind":"text","text":"上文"},{"kind":"file","token":"b"},
            {"kind":"text","text":"下文"},{"kind":"file","token":"a"}
        ]);
        let parts = serde_json::from_value::<Vec<Part>>(data).unwrap();
        assert_eq!(rich_run(&parts), 0);
        assert_eq!(validate(parts, Some(2)).unwrap().tokens, ["b", "a"]);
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
        assert_eq!(validate(split, None).unwrap().tokens, ["a", "b"]);
        assert!(
            serde_json::from_value::<Part>(
                serde_json::json!({"kind":"memberFile","token":"b","picture":true})
            )
            .is_err()
        );
        assert!(
            validate(
                vec![Part::File {
                    token: "b".into(),
                    picture: false
                }],
                Some(2)
            )
            .is_err()
        );
        assert!(validate(vec![Part::Image { data: "bad".into() }], None).is_err());
        assert!(
            serde_json::from_value::<Part>(
                serde_json::json!({"kind":"file","token":"a","path":"untrusted"})
            )
            .is_err()
        );
        assert!(
            validate(
                (0..33)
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
