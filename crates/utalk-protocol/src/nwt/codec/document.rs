use super::*;
use crate::FileMeta;

impl Offer {
    pub fn meta(&self) -> FileMeta {
        FileMeta {
            id: self.fid as u32,
            name: self.name.clone(),
            size: self.size,
            image: self.digest.is_some(),
            modified: 0,
        }
    }
}

pub(super) fn rich_text(part: Value, document: &str) -> String {
    let dt = if part.is_array() { part } else { json!([part]) };
    let control = dt
        .as_array()
        .is_some_and(|parts| parts.iter().any(|part| part.get("retrieve").is_some()));
    let font = if control {
        json!({"s":"10"})
    } else {
        json!({"n":"微软雅黑","s":"9","c":"0x000000","b":"0","i":"0","u":"0"})
    };
    let content = json!({"app":"shiyeline","type":if control{"4"}else{"0"},"ver":"6.0","id":document,"dt":dt,"ft":font});
    escape(&content.to_string()).replace(' ', "&nbsp;")
}
pub fn message(id: u64, part: Value) -> Vec<u8> {
    direct_document(id, part, &Uuid::new_v4().simple().to_string(), None)
}
pub fn retrieve(target: &str) -> Value {
    // 3.4.3055 accepts the v field alone. Do not echo the optional original message (m).
    json!([{"txt":{"t":"compatible","v":"请使用新版客户端查看撤回提示"}},{"retrieve":{"v":target}}])
}
/// `queued` is when a message waited for its recipient (Unix seconds). It
/// goes out like a 内网通 replay of its own queue: OFFLINE 1 with the
/// original MSG_TIME (3.4.3055 FUN_005bc200), and the receiver shows that time.
pub fn direct_document(id: u64, part: Value, document: &str, queued: Option<u64>) -> Vec<u8> {
    document_frame(id, part, document, queued, false)
}
/// A 密聊 message: HIDE_RECORD 1, so 内网通 shows 此条消息不保存 and keeps
/// no record of it.
pub fn secret_document(id: u64, part: Value, document: &str) -> Vec<u8> {
    document_frame(id, part, document, None, true)
}
fn document_frame(
    id: u64,
    part: Value,
    document: &str,
    queued: Option<u64>,
    secret: bool,
) -> Vec<u8> {
    let body = rich_text(part, document);
    let (time, offline) = queued.map_or((0, 0), |t| (t, 1));
    let hidden = u8::from(secret);
    encode(
        1004,
        format!(
            "<MSG_ID>{id}</MSG_ID><RECEIPT>0</RECEIPT><MSG>{body}</MSG><MSG_TIME>{time}</MSG_TIME><OFFLINE>{offline}</OFFLINE><HIDE_RECORD>{hidden}</HIDE_RECORD>"
        ),
    )
}
#[cfg(feature = "test-fixtures")]
pub fn mixed_fixture(id: u64) -> Vec<u8> {
    let content = escape(include_str!("../../../tests/fixtures/nwt-3055-mixed.json"));
    encode(
        1004,
        format!("<MSG_ID>{id}</MSG_ID><MSG>{content}</MSG><HIDE_RECORD>0</HIDE_RECORD>"),
    )
}
pub fn receipt(id: u64) -> Vec<u8> {
    encode(1005, format!("<MSG_ID>{id}</MSG_ID>"))
}
pub fn offer(o: &Offer, mtime: u64) -> Vec<u8> {
    if let Some(d) = o.digest {
        return message(
            o.task,
            json!({"img":{"t":"feihu","v":format!("{}|{}",o.fid,hex::encode(d))}}),
        );
    }
    encode(
        1009,
        format!(
            "<TASK_ID>{}</TASK_ID><FILE_ID>{}</FILE_ID><NAME>{}</NAME><PWD/><SIZE>{}</SIZE><LAST_MODIFY>{mtime}</LAST_MODIFY><OFFLINE>0</OFFLINE>",
            o.task,
            o.fid,
            escape(&o.name),
            o.size
        ),
    )
}
pub fn operation(task: u64, receiver: bool, op: u8) -> Vec<u8> {
    encode(
        if receiver { 1011 } else { 1010 },
        format!("<TASK_ID>{task}</TASK_ID><OP>{op}</OP>"),
    )
}
/// Ask the sender to dial our reverse port. `task` is our own number for
/// the attempt. The sender echoes it in the stream hello.
pub fn reverse_file(task: u64) -> Vec<u8> {
    encode(1019, format!("<TASK_ID>{task}</TASK_ID>"))
}
pub fn complete(task: u64, size: u64) -> Vec<u8> {
    encode(
        1012,
        format!(
            "<TASK_ID>{task}</TASK_ID><TOTAL_SIZE>{size}</TOTAL_SIZE><RECVD_SIZE>{size}</RECVD_SIZE><SPEED>已完成</SPEED>"
        ),
    )
}

pub(super) fn link(mut value: &Value) -> Option<&str> {
    for _ in 0..2 {
        if !value.is_object() {
            break;
        }
        value = ["href", "url", "lnk", "link", "target", "v"]
            .iter()
            .find_map(|k| value.get(*k))?;
    }
    let s = value.as_str()?;
    let lower = s.to_ascii_lowercase();
    ((lower.starts_with("https://") || lower.starts_with("http://"))
        && !s.chars().any(|c| c.is_whitespace() || c.is_control()))
    .then_some(s)
}
/// How 3.4.3055 delivered a direct 1004. A 密聊 message (HIDE_RECORD) is
/// marked 此条消息不保存 and kept out of the record. The offline queue
/// (FUN_004d6df0) resends a stored message with a new MSG_ID, OFFLINE 1 and
/// its original MSG_TIME, which live messages leave at 0.
pub(super) fn delivered(root: Node, payload: Payload) -> Payload {
    let Payload::Message {
        message,
        document,
        parts,
    } = payload
    else {
        return payload;
    };
    let flag = |name| field(root, name).unwrap_or("0").trim() != "0";
    let sent_at = field(root, "MSG_TIME")
        .and_then(|s| s.trim().parse::<u64>().ok())
        .filter(|&t| t > 0 && flag("OFFLINE"));
    match sent_at {
        _ if flag("HIDE_RECORD") => Payload::Secret { message, parts },
        Some(sent_at) => Payload::Replay {
            message,
            document,
            parts,
            sent_at,
        },
        None => Payload::Message {
            message,
            document,
            parts,
        },
    }
}
pub(super) fn content(root: Node, id: u64, group: bool) -> Option<Payload> {
    if group && field(root, "HIDE_RECORD").unwrap_or("0") != "0" {
        return None;
    }
    let body: Value = serde_json::from_str(field(root, "MSG")?).ok()?;
    // 3.4.3055 (FUN_005f6dd0) reads ver, app, id and type only when present.
    // An envelope without them is a plain message.
    let kind = match body.get("type") {
        None => Some(0),
        Some(Value::String(s)) => s.parse::<u8>().ok(),
        Some(v) => v.as_u64().and_then(|v| u8::try_from(v).ok()),
    };
    let recall = kind == Some(4);
    if !body.get("app").is_none_or(|app| app == "shiyeline") || !matches!(kind, Some(0 | 1 | 4)) {
        return None;
    }
    let parts = body["dt"].as_array()?;
    if !(1..=256).contains(&parts.len()) {
        return None;
    }
    let document = body["id"]
        .as_str()
        .and_then(|s| wire::device_id(s.as_bytes()));
    if recall {
        let control = match parts.as_slice() {
            [control] => control,
            [hint, control]
                if hint.as_object()?.len() == 1
                    && hint["txt"]["t"] == "compatible"
                    && hint["txt"]["v"].is_string() =>
            {
                control
            }
            _ => return None,
        };
        let obj = control["retrieve"].as_object()?;
        if control.as_object()?.len() != 1 || obj.keys().any(|k| k != "v" && k != "m") {
            return None;
        }
        let target = wire::device_id(obj.get("v")?.as_str()?.as_bytes())?;
        if document.as_ref()? == &target {
            return None;
        }
        if let Some(original) = obj.get("m") {
            let raw = original.as_str()?;
            if !raw.is_empty() {
                let msg: Value = serde_json::from_str(raw).ok()?;
                if msg["id"].as_str()?.to_ascii_lowercase() != target {
                    return None;
                }
            }
        }
        return Some(Payload::Retrieve {
            message: id,
            target,
        });
    }
    let mut text = String::new();
    let mut output = vec![];
    let mut images = std::collections::HashSet::new();
    let mut total = 0;
    let mut flush = |text: &mut String, output: &mut Vec<Part>| {
        if !text.trim().is_empty() {
            total += utalk_domain::faces::visible_len(text);
            if total > MAX_TEXT || !valid_text(text) {
                return None;
            }
            // Classic's RichEdit emits a bare CR between pasted lines, including
            // the line after a quote. Keep the wire size check above this step.
            if text.contains('\r') {
                *text = text.replace("\r\n", "\n").replace('\r', "\n");
            }
            output.push(Part::Text(std::mem::take(text)));
        } else {
            text.clear()
        }
        Some(())
    };
    let links = ["lnk", "link", "href", "url", "hyperlink"];
    let mut shares = std::collections::HashSet::new();
    for (index, part) in parts.iter().enumerate() {
        // A group attachment, or a direct 离线文件 (the same card).
        if part.get("file2").is_some() {
            let offer = share::attachment(part)?;
            if !shares.insert(offer.id.clone()) || shares.len() > 32 {
                return None;
            }
            flush(&mut text, &mut output)?;
            output.push(Part::Share(offer));
            continue;
        }
        // Only suppress an upgrade hint adjacent to the card it describes.
        if part.as_object()?.len() == 1
            && part["txt"]["t"] == "compatible"
            && parts
                .get(index + 1)
                .is_some_and(|next| next.get("file2").is_some())
        {
            continue;
        }
        if ["file", "file2", "retrieve"]
            .iter()
            .any(|k| part.get(*k).is_some())
        {
            return None;
        }
        if let Some(img) = part.get("img") {
            // 3.4.3055 sends its built-in faces as "feihu" with the face's
            // Emotion.xml Id, or its Image file name when it has no Id
            // ({"t":"feihu","v":"1326"}, {"t":"feihu","v":"2017.gif"}),
            // unlike a picture's "<fid>|<md5>". It also reads "sys" (by file name,
            // what uTalk sends), "md5"
            // (the user's own saved faces, by digest) and "p2p". A face
            // becomes an inline token the desktop draws from the imported
            // library.
            match img["t"].as_str() {
                Some("feihu") if img["v"].as_str().is_some_and(classic_face) => {
                    let v = img["v"].as_str().unwrap_or_default();
                    let face = if v.bytes().all(|b| b.is_ascii_digit()) {
                        v.parse().ok().and_then(utalk_domain::faces::by_id)
                    } else {
                        utalk_domain::faces::by_file(v)
                    }
                    .and_then(|d| utalk_domain::faces::token(&d));
                    text.push_str(face.as_deref().unwrap_or(utalk_domain::faces::FALLBACK));
                    continue;
                }
                Some("sys") => {
                    match img["v"].as_str().and_then(utalk_domain::faces::by_file) {
                        Some(digest) => text.push_str(
                            &utalk_domain::faces::token(&digest).expect("library digest"),
                        ),
                        None => text.push_str(utalk_domain::faces::FALLBACK),
                    }
                    continue;
                }
                Some("md5") => {
                    match img["v"].as_str().and_then(Face::parse) {
                        Some(face) => text.push_str(&face.token()),
                        None => text.push_str(utalk_domain::faces::FALLBACK),
                    }
                    continue;
                }
                Some("p2p") => {
                    text.push_str("[图片]");
                    continue;
                }
                _ => {}
            }
            if img["t"] != "feihu" || images.len() >= 16 {
                return None;
            }
            let (fid, d) = img["v"].as_str()?.split_once('|')?;
            let fid = number(fid)?;
            let digest = hex::decode(d).ok()?.try_into().ok()?;
            if !images.insert(fid) {
                return None;
            }
            flush(&mut text, &mut output)?;
            output.push(Part::Image(Offer {
                task: id,
                fid,
                name: format!("图片-{fid}.png"),
                size: 0,
                digest: Some(digest),
            }));
        } else if let Some(v) = links.iter().find_map(|k| part.get(*k)) {
            text.push_str(link(v)?)
        } else if let Some(v) = part.get("txt").or_else(|| part.get("text")) {
            let t = v.get("t").and_then(Value::as_str).unwrap_or("normal");
            if links.contains(&t)
                || links
                    .iter()
                    .chain(["target"].iter())
                    .any(|k| v.get(*k).is_some())
            {
                text.push_str(link(v)?)
            } else if matches!(t, "normal" | "compatible" | "sys" | "md") {
                text.push_str(v.as_str().or_else(|| v["v"].as_str())?)
            } else {
                return None;
            }
        } else if part.get("br").or_else(|| part.get("nl")).is_some() {
            text.push('\n')
        } else {
            let fmt = part.get("fmt")?;
            if matches!(
                fmt.get("t")
                    .or_else(|| fmt.get("v"))
                    .unwrap_or(fmt)
                    .as_str(),
                Some("nl" | "br" | "\n")
            ) {
                text.push('\n')
            }
        }
    }
    flush(&mut text, &mut output)?;
    (!output.is_empty()).then_some(Payload::Message {
        message: id,
        document,
        parts: output,
    })
}

pub(super) fn file(root: Node) -> Option<Offer> {
    if !field(root, "PWD").unwrap_or_default().is_empty()
        || field(root, "OFFLINE").unwrap_or("0") != "0"
    {
        return None;
    }
    let name = field(root, "NAME")?.rsplit(['\\', '/']).next()?.to_string();
    Some(Offer {
        task: number(field(root, "TASK_ID")?)?,
        fid: number(field(root, "FILE_ID")?)?,
        size: number(field(root, "SIZE")?)?,
        name,
        digest: None,
    })
}

/// A built-in face in a "feihu" part: an Emotion.xml Id, or an Image file
/// name for faces without one.
fn classic_face(v: &str) -> bool {
    let lower = v.to_ascii_lowercase();
    (!v.is_empty() && v.len() <= 9 && v.bytes().all(|b| b.is_ascii_digit()))
        || (v.len() <= 64
            && !v.contains(['|', '/', '\\', ':'])
            && (lower.ends_with(".gif") || lower.ends_with(".png")))
}
