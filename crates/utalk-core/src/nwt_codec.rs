//! Classic ENet documents. This legacy wire format does not authenticate a peer.
//! Protocol references and the independent v0.9.5 fixture are in docs/compatibility.md.
use super::{NativeInfo, NativeStatus, nwt_text::valid_text};
use roxmltree::Node;
use serde_json::{Value, json};
use utalk_protocol::nwt as wire;
use uuid::Uuid;
use xtea::{
    Xtea,
    cipher::{Block, BlockCipherDecrypt, BlockCipherEncrypt, KeyInit},
};

pub(crate) mod group;
pub(crate) mod share;

pub(super) const LIMIT: usize = 65536;

#[derive(Debug, Clone, PartialEq)]
pub(super) enum Payload {
    Share(share::Control),
    Group(Box<group::Frame>),
    Profile {
        name: String,
        department: String,
        info: NativeInfo,
        chat: bool,
        port: Option<u16>,
    },
    Retrieve {
        message: u64,
        target: String,
    },
    Message {
        message: u64,
        document: Option<String>,
        parts: Vec<Part>,
    },
    Ack {
        ack: u64,
    },
    Failed {
        failed: u64,
    },
    Quit,
    Lost,
    Folder(FolderOffer),
    FolderOp {
        task: String,
        from_receiver: bool,
        op: u8,
    },
    Offer(Offer),
    Operation {
        task: u64,
        from_receiver: bool,
        op: u8,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) enum Part {
    Share(share::Attachment),
    Text(String),
    Image(Offer),
}
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) struct Offer {
    pub task: u64,
    pub fid: u64,
    pub name: String,
    pub size: u64,
    pub digest: Option<[u8; 16]>,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct FolderOffer {
    pub task: String,
    pub name: String,
    pub size: u64,
    pub max_path: u64,
    pub max_file: u64,
}

pub(super) fn folder_offer(o: &FolderOffer) -> Vec<u8> {
    encode(
        1013,
        format!(
            "<TASK_ID>{}</TASK_ID><FOLDER_NAME>{}</FOLDER_NAME><FOLDER_SIZE>{}</FOLDER_SIZE><MAX_ITEM_PATH>{}</MAX_ITEM_PATH><MAX_ITEM_SIZE>{}</MAX_ITEM_SIZE><OFFLINE>0</OFFLINE>",
            escape(&o.task),
            // Classic shows the leaf after the last backslash. Never disclose the source path.
            escape(&format!("C:\\{}", o.name)),
            o.size,
            o.max_path,
            o.max_file
        ),
    )
}
pub(super) fn folder_op(task: &str, receiver: bool, op: u8) -> Vec<u8> {
    encode(
        if receiver { 1015 } else { 1014 },
        format!("<TASK_ID>{}</TASK_ID><OP>{op}</OP>", escape(task)),
    )
}
fn parse_folder(code: u32, root: Node) -> Option<Payload> {
    let task = field(root, "TASK_ID")?;
    if task.is_empty()
        || task.len() > 128
        || !task
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_:.{}".contains(&b))
    {
        return None;
    }
    if code != 1013 {
        let op = field(root, "OP")?.parse().ok()?;
        return (1..=3).contains(&op).then(|| Payload::FolderOp {
            task: task.into(),
            from_receiver: code == 1015,
            op,
        });
    }
    if field(root, "OFFLINE").unwrap_or("0") != "0" {
        return None;
    }
    let offer = FolderOffer {
        task: task.into(),
        name: field(root, "FOLDER_NAME")?
            .rsplit(['\\', '/'])
            .next()?
            .into(),
        size: number(field(root, "FOLDER_SIZE")?)?,
        max_path: number(field(root, "MAX_ITEM_PATH")?)?,
        max_file: number(field(root, "MAX_ITEM_SIZE")?)?,
    };
    (offer.max_path <= crate::folders::PATH_LIMIT as u64 && offer.max_file <= offer.size)
        .then_some(Payload::Folder(offer))
}

fn transform(body: &mut [u8], send: bool) {
    // Classic stores words in network order. RustCrypto uses little-endian words.
    let words: [u32; 4] = [0x38617366, 0x686A406B, 0x372A3230, 0x68626C61];
    let cipher = Xtea::new_from_slice(&words.map(u32::to_le_bytes).concat()).unwrap();
    for chunk in body.as_chunks_mut::<8>().0 {
        let mut block = Block::<Xtea>::default();
        block.copy_from_slice(chunk);
        for word in block.as_chunks_mut::<4>().0 {
            word.reverse()
        }
        if send {
            cipher.encrypt_block(&mut block)
        } else {
            cipher.decrypt_block(&mut block)
        }
        for word in block.as_chunks_mut::<4>().0 {
            word.reverse()
        }
        chunk.copy_from_slice(&block);
    }
}

pub(super) fn command(data: &[u8]) -> Option<u32> {
    if !(8..=LIMIT).contains(&data.len()) || data[..4] != (data.len() as u32).to_be_bytes() {
        return None;
    }
    Some(u32::from_be_bytes(data[4..8].try_into().ok()?))
}

pub(super) fn tag(code: u32) -> Option<&'static str> {
    Some(match code {
        1000 => "X_HANDSHARK",
        1001 => "X_CHANGE_STATUS",
        1003 => "X_CHANGE_INFO",
        1004 => "X_SEND_MSG",
        1005 => "X_SEND_MSG_ACK",
        1009 => "X_SEND_FILE",
        1010 => "X_OPERATE_SEND_FILE",
        1011 => "X_OPERATE_RECV_FILE",
        1012 => "X_PROGRESS_RECV_FILE",
        1013 => "X_SEND_FOLDER",
        1014 => "X_OPERATE_SEND_FOLDER",
        1015 => "X_OPERATE_RECV_FOLDER",
        1017 => "X_QUIT",
        1018 => "X_READY",
        5004 => "X_SHARE_DOWNLOAD_FILE",
        5005 => "X_SHARE_DOWNLOAD_FILE_RSP",
        5006 => "X_SHARE_DOWNLOAD_FOLDER",
        5007 => "X_SHARE_DOWNLOAD_FOLDER_RSP",
        3000..=3011 => group::TAGS[(code - 3000) as usize],
        _ => return None,
    })
}
fn escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}
fn encode(code: u32, body: String) -> Vec<u8> {
    let root = tag(code).unwrap();
    let doc = format!(r#"<{root} docver="1">{body}</{root}>"#);
    let mut bytes = Vec::with_capacity(doc.len() + 8);
    bytes.extend(((doc.len() + 8) as u32).to_be_bytes());
    bytes.extend(code.to_be_bytes());
    bytes.extend(doc.as_bytes());
    transform(&mut bytes[8..], true);
    bytes
}

// Classic 3.4.3055 disconnects after the compact handshake. Retain the
// complete field set, including empty entries for unsupported features.
pub(super) fn hello(uid: &str, name: &str, department: &str, port: u16) -> [Vec<u8>; 2] {
    hello_card(uid, name, department, port, &super::OwnCard::default())
}
fn card_fields(name: &str, department: &str, card: &super::OwnCard) -> String {
    let (name, department, sign) = (escape(name), escape(department), escape(&card.signature));
    let (id, hash) = card
        .image
        .as_ref()
        .map(|(id, hash, _)| (*id, hex::encode_upper(hash)))
        .unwrap_or_default();
    let status = card.status;
    format!(
        "<NAME>{name}</NAME><GROUP>Default</GROUP><CORPORATION></CORPORATION><DEPARTMENT>{department}</DEPARTMENT>\
        <SEX>0</SEX><POST></POST><TEL></TEL><MOBILE></MOBILE><EMAIL></EMAIL>\
        <SIGN>{sign}</SIGN><SYS_FACE>0</SYS_FACE><USER_FACE id=\"{id}\">{hash}</USER_FACE>\
        <STATUS>{status}</STATUS><ACTIVE_SEND>0</ACTIVE_SEND><ONLINE_POPUP>0</ONLINE_POPUP>\
        <HIDE_IP>0</HIDE_IP><COLOR_NAME>0</COLOR_NAME><SORT_NAME>0</SORT_NAME><DECORATE_NAME>0</DECORATE_NAME>"
    )
}
pub(super) fn changed_card(name: &str, department: &str, card: &super::OwnCard) -> Vec<u8> {
    encode(1003, card_fields(name, department, card))
}
pub(super) fn hello_card(
    uid: &str,
    name: &str,
    department: &str,
    port: u16,
    card: &super::OwnCard,
) -> [Vec<u8>; 2] {
    let fields = card_fields(name, department, card);
    let now = super::SystemTime::now()
        .duration_since(super::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let folders = if port == 0 { "" } else { "2:1" };
    let files = if port == 0 { "" } else { "1" };
    let port = port.swap_bytes();
    [
        encode(
            1000,
            format!(
                "<FEATURE><MAJOR>3</MAJOR><MINOR>4</MINOR><BUILD>3055</BUILD><APP>1</APP>\
                 <MSG>2:1</MSG><FILE_TRAN>{files}</FILE_TRAN><FOLDER_TRAN>{folders}</FOLDER_TRAN>\
                 <REMOTE_ASSISTANCE></REMOTE_ASSISTANCE><FILE_SHARE></FILE_SHARE>\
                 <QGROUP>2:1</QGROUP><QGROUP_MSG>2:1</QGROUP_MSG><QGROUP_FILE></QGROUP_FILE>\
                 <QGROUP_FOLDER></QGROUP_FOLDER><OFFLINE_MSG></OFFLINE_MSG><OFFLINE_FILE></OFFLINE_FILE>\
                 <LAN_UPDATE></LAN_UPDATE><HIDE_RECORD></HIDE_RECORD></FEATURE>\
                 <INFO><CORP_ID>{uid}</CORP_ID><CORP_TIME>{now}</CORP_TIME>{fields}</INFO>\
                 <NET><FILE_TRAN_TCP_PORT>{port}</FILE_TRAN_TCP_PORT><FILE_TRAN_ENET_PORT>0</FILE_TRAN_ENET_PORT>\
                 <FOLDER_TRAN_TCP_PORT>{port}</FOLDER_TRAN_TCP_PORT><FOLDER_TRAN_ENET_PORT>0</FOLDER_TRAN_ENET_PORT>\
                 <FILE_TRAN_TCP_REVERSE_PORT>0</FILE_TRAN_TCP_REVERSE_PORT><FILE_TRAN_ENET_REVERSE_PORT>0</FILE_TRAN_ENET_REVERSE_PORT>\
                 <FOLDER_TRAN_TCP_REVERSE_PORT>0</FOLDER_TRAN_TCP_REVERSE_PORT><FOLDER_TRAN_ENET_REVERSE_PORT>0</FOLDER_TRAN_ENET_REVERSE_PORT>\
                 <LAN_UPDATE_HTTP_PORT>0</LAN_UPDATE_HTTP_PORT></NET>"
            ),
        ),
        encode(1018, format!("<USER_ID>{uid}</USER_ID><PARAM>0</PARAM>")),
    ]
}

fn rich_text(part: Value, document: &str) -> String {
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
pub(super) fn message(id: u64, part: Value) -> Vec<u8> {
    direct_document(id, part, &Uuid::new_v4().simple().to_string())
}
pub(super) fn retrieve(target: &str) -> Value {
    // 3.4.3055 accepts the v field alone. Do not echo the optional original message (m).
    json!([{"txt":{"t":"compatible","v":"请使用新版客户端查看撤回提示"}},{"retrieve":{"v":target}}])
}
pub(super) fn direct_document(id: u64, part: Value, document: &str) -> Vec<u8> {
    let body = rich_text(part, document);
    encode(
        1004,
        format!(
            "<MSG_ID>{id}</MSG_ID><RECEIPT>0</RECEIPT><MSG>{body}</MSG><MSG_TIME>0</MSG_TIME><OFFLINE>0</OFFLINE><HIDE_RECORD>0</HIDE_RECORD>"
        ),
    )
}
#[cfg(test)]
pub(super) fn mixed_fixture(id: u64) -> Vec<u8> {
    let content = escape(include_str!("../tests/fixtures/nwt-3055-mixed.json"));
    encode(
        1004,
        format!("<MSG_ID>{id}</MSG_ID><MSG>{content}</MSG><HIDE_RECORD>0</HIDE_RECORD>"),
    )
}
pub(super) fn receipt(id: u64) -> Vec<u8> {
    encode(1005, format!("<MSG_ID>{id}</MSG_ID>"))
}
pub(super) fn offer(o: &Offer, mtime: u64) -> Vec<u8> {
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
pub(super) fn operation(task: u64, receiver: bool, op: u8) -> Vec<u8> {
    encode(
        if receiver { 1011 } else { 1010 },
        format!("<TASK_ID>{task}</TASK_ID><OP>{op}</OP>"),
    )
}
pub(super) fn complete(task: u64, size: u64) -> Vec<u8> {
    encode(
        1012,
        format!(
            "<TASK_ID>{task}</TASK_ID><TOTAL_SIZE>{size}</TOTAL_SIZE><RECVD_SIZE>{size}</RECVD_SIZE><SPEED>已完成</SPEED>"
        ),
    )
}

fn child<'a, 'b>(node: Node<'a, 'b>, key: &str) -> Option<Node<'a, 'b>> {
    node.children().find(|n| n.has_tag_name(key))
}
fn field<'a, 'b>(node: Node<'a, 'b>, key: &str) -> Option<&'a str> {
    child(node, key)?.text()
}
fn number(s: &str) -> Option<u64> {
    (s.len() <= 20 && s.bytes().all(|b| b.is_ascii_digit()))
        .then(|| s.parse().ok())
        .flatten()
        .filter(|&v| v > 0)
}
fn link(mut value: &Value) -> Option<&str> {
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
fn content(root: Node, id: u64, group: bool) -> Option<Payload> {
    if field(root, "HIDE_RECORD").unwrap_or("0") != "0" {
        return None;
    }
    let body: Value = serde_json::from_str(field(root, "MSG")?).ok()?;
    let recall = body["type"] == "4" || body["type"] == 4;
    if body["app"] != "shiyeline"
        || !(recall
            || matches!(body["type"].as_str(), Some("0" | "1"))
            || matches!(body["type"].as_u64(), Some(0 | 1)))
    {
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
            total += text.chars().count();
            if total > super::nwt_text::MAX_TEXT || !valid_text(text) {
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
        if group && part.get("file2").is_some() {
            let offer = share::attachment(part)?;
            if !shares.insert(offer.id.clone()) || shares.len() > 32 {
                return None;
            }
            flush(&mut text, &mut output)?;
            output.push(Part::Share(offer));
            continue;
        }
        // Only suppress an upgrade hint adjacent to the card it describes.
        if group
            && part.as_object()?.len() == 1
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

fn file(root: Node) -> Option<Offer> {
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

fn status(node: Node) -> Option<NativeStatus> {
    Some(match field(node, "STATUS")?.trim() {
        "0" => NativeStatus::Available,
        "1" => NativeStatus::Busy,
        "2" => NativeStatus::Meeting,
        "3" => NativeStatus::Away,
        _ => return None,
    })
}

trait ProfileUpdate {
    fn update(&mut self, info: Node);
}
impl ProfileUpdate for NativeInfo {
    fn update(&mut self, info: Node) {
        if child(info, "STATUS").is_some() {
            self.status = status(info);
        }
        if let Some(sign) = child(info, "SIGN") {
            let value = sign.text().unwrap_or_default().trim();
            if value.chars().count() <= 256 && !value.chars().any(char::is_control) {
                self.signature = value.to_owned();
            }
        }
        // Resolve the photo only on an explicit request, from the active
        // peer's own file service. Never follow a path supplied by a card.
        if let Some(face) = child(info, "USER_FACE") {
            self.avatar = face.attribute("id").and_then(number).zip(
                face.text()
                    .filter(|s| s.len() == 32)
                    .and_then(|s| hex::decode(s).ok()?.try_into().ok()),
            );
            self.custom_avatar = self.avatar.is_some();
        }
    }
}

fn sanitize_company_id(body: &mut [u8]) {
    const OPEN: &[u8] = b"<CORP_ID>";
    if let Some(pos) = body.windows(OPEN.len()).position(|p| p == OPEN) {
        let start = pos + OPEN.len();
        let Some(n) = body[start..].windows(10).position(|p| p == b"</CORP_ID>") else {
            return;
        };

        if n <= 128 && !body[start..start + n].contains(&b'<') {
            body[start..start + n].fill(b'0');
        }
    }
}

#[derive(Default)]
pub(super) struct Session {
    pub ready: bool,
    pub chat: bool,
    pub port: Option<u16>,
    pub sent: bool,
    early_folders: Vec<FolderOffer>,
    initial: bool,
    info: NativeInfo,
    name: String,
    department: String,
}
impl Session {
    pub fn supports(&self, bytes: &[u8], file: bool) -> bool {
        if !file {
            return self.chat;
        }
        let code = bytes
            .get(4..8)
            .map(|p| u32::from_be_bytes(p.try_into().unwrap()));
        match code {
            Some(1013..=1015) => self.info.folder_port.is_some(),
            Some(3011) => {
                self.chat
                    && self.info.groups
                    && (self.port.is_some() || self.info.folder_port.is_some())
            }
            Some(5004 | 5005) => self.chat && self.info.groups && self.port.is_some(),
            Some(5006 | 5007) => self.chat && self.info.groups && self.info.folder_port.is_some(),
            _ => self.port.is_some(),
        }
    }

    pub fn receive(&mut self, uid: &str, mut data: Vec<u8>) -> Result<Vec<Payload>, ()> {
        let code = command(&data).ok_or(())?;
        if code == 4 {
            if data.len() != wire::SIZE
                || data[62] != 0
                || data[8..16] != [0, 0, 0, 1, 0x5f, 0xc1, 0xd8, 0xec]
                || wire::device_id(&data[30..62]).as_deref() != Some(uid)
            {
                return Err(());
            }
            return Ok(vec![]);
        }
        let Some(tag) = tag(code) else {
            return Ok(vec![]);
        };
        transform(&mut data[8..], false);
        if code == 1000 {
            // Some Windows Classic builds put a fixed-width binary company ID
            // inside XML. We don't use that field. Leave every other byte intact.
            sanitize_company_id(&mut data[8..]);
        }
        let xml = std::str::from_utf8(&data[8..])
            .map_err(|_| ())?
            .trim_end_matches('\0')
            .replace("&nbsp;", " ");

        // Classic clients use an inconsistent closing tag in group metadata.
        let xml = if (3000..=3011).contains(&code) {
            xml.replace("</GROUP_INFO_VER>", "</QGROUP_INFO_VER>")
        } else {
            xml
        };
        if xml.contains("<!") {
            return Err(());
        }
        let doc = roxmltree::Document::parse_with_options(
            &xml,
            roxmltree::ParsingOptions {
                nodes_limit: 1800,
                ..Default::default()
            },
        )
        .map_err(|_| ())?;
        let root = doc.root_element();
        if !root.has_tag_name(tag) || root.descendants().filter(Node::is_element).count() > 600 {
            return Err(());
        }
        match code {
            1018 => {
                if !field(root, "USER_ID").is_some_and(|s| s.eq_ignore_ascii_case(uid)) {
                    return Err(());
                }
                self.ready = true;
            }
            1001 if self.sent => {
                let Some(next) = status(root) else {
                    return Ok(vec![]);
                };
                if self.info.status == Some(next) {
                    return Ok(vec![]);
                }
                self.info.status = Some(next);
            }
            1000 | 1003 => {
                if code == 1003 && !self.sent {
                    return Ok(vec![]);
                }
                let info = if code == 1000 {
                    child(root, "INFO").ok_or(())?
                } else {
                    child(root, "INFO").unwrap_or(root)
                };
                if code == 1000 {
                    self.early_folders.clear();
                    self.info = NativeInfo::default();
                    self.name.clear();
                    self.department.clear();
                }
                self.info.update(info);
                if let Some(name) = field(info, "NAME").map(str::trim).filter(|s| {
                    !s.is_empty() && s.chars().count() <= 64 && !s.chars().any(char::is_control)
                }) {
                    self.name = name.to_string()
                }
                if let Some(dept) = child(info, "DEPARTMENT") {
                    let parts: Vec<_> = dept
                        .text()
                        .unwrap_or_default()
                        .split('/')
                        .map(str::trim)
                        .collect();
                    // An empty element explicitly clears the department. A malformed
                    // partial update must not remove the user's last valid group.
                    if parts == [""] {
                        self.department.clear();
                    } else if parts.len() <= 3
                        && parts.iter().all(|s| {
                            !s.is_empty()
                                && s.chars().count() <= 32
                                && !s.chars().any(char::is_control)
                        })
                    {
                        self.department = parts.join("/");
                    }
                }
                if code == 1000 {
                    self.initial = true;
                    let supported = |name| {
                        child(root, "FEATURE")
                            .and_then(|f| field(f, name))
                            .is_some_and(|s| !matches!(s.trim(), "" | "0"))
                    };
                    self.chat = supported("MSG");
                    self.info.groups = supported("QGROUP") && supported("QGROUP_MSG");
                    self.info.folder_port = child(root, "NET")
                        .and_then(|n| field(n, "FOLDER_TRAN_TCP_PORT"))
                        .and_then(|s| s.parse::<u16>().ok())
                        .map(u16::swap_bytes)
                        .filter(|&p| p >= 1024 && supported("FOLDER_TRAN"));
                    self.port = child(root, "NET")
                        .and_then(|n| field(n, "FILE_TRAN_TCP_PORT"))
                        .and_then(|s| s.parse::<u16>().ok())
                        .map(u16::swap_bytes)
                        .filter(|&p| p >= 1024 && supported("FILE_TRAN"));
                }
            }
            // On reconnect Classic may replay pending offers between profile
            // and READY. Do not grant a route before the handshake completes.
            1013..=1014 if !self.sent && self.initial && self.info.folder_port.is_some() => {
                match parse_folder(code, root) {
                    Some(Payload::Folder(offer))
                        if self.early_folders.len() < 16
                            && !self.early_folders.iter().any(|o| o.task == offer.task) =>
                    {
                        self.early_folders.push(offer)
                    }
                    Some(Payload::FolderOp { task, op: 1, .. }) => {
                        self.early_folders.retain(|o| o.task != task)
                    }
                    _ => {}
                }
                return Ok(vec![]);
            }
            _ if !self.sent => return Ok(vec![]),
            1017 => return Ok(vec![Payload::Quit]),
            5004..=5007 if self.chat && self.info.groups => {
                return Ok(share::parse(code, root)
                    .map(Payload::Share)
                    .into_iter()
                    .collect());
            }
            3000..=3011 if self.chat && self.info.groups => {
                return Ok(group::parse(code, root)
                    .map(Box::new)
                    .map(Payload::Group)
                    .into_iter()
                    .collect());
            }
            1004 | 1005 if self.chat => {
                let Some(id) = field(root, "MSG_ID").and_then(number) else {
                    return Ok(vec![]);
                };
                return Ok(if code == 1005 {
                    vec![Payload::Ack { ack: id }]
                } else {
                    content(root, id, false).into_iter().collect()
                });
            }
            1009 if self.port.is_some() => {
                return Ok(file(root).map(Payload::Offer).into_iter().collect());
            }
            1013..=1015 if self.info.folder_port.is_some() => {
                return Ok(parse_folder(code, root).into_iter().collect());
            }
            1010 | 1011 => {
                if let (Some(task), Some(op @ 1..=3)) = (
                    field(root, "TASK_ID").and_then(number),
                    field(root, "OP").and_then(|s| s.parse().ok()),
                ) {
                    return Ok(vec![Payload::Operation {
                        task,
                        op,
                        from_receiver: code == 1011,
                    }]);
                }
                return Ok(vec![]);
            }
            _ => return Ok(vec![]),
        }
        if self.ready && self.initial && !self.name.is_empty() {
            self.sent = true;
            let mut events = vec![Payload::Profile {
                name: self.name.clone(),
                department: self.department.clone(),
                info: self.info.clone(),
                chat: self.chat,
                port: self.port,
            }];
            events.extend(self.early_folders.drain(..).map(Payload::Folder));
            Ok(events)
        } else {
            Ok(vec![])
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn classic_document_fixtures_and_control_boundaries() {
        let samples: Value =
            serde_json::from_str(include_str!("../tests/fixtures/nwt-3055-documents.json"))
                .unwrap();
        let mut session = Session {
            chat: true,
            sent: true,
            ..Default::default()
        };
        let mut decode = |msg: &Value| {
            let buf = encode(
                1004,
                format!(
                    "<MSG_ID>14</MSG_ID><MSG>{}</MSG><HIDE_RECORD>0</HIDE_RECORD>",
                    escape(&msg.to_string())
                ),
            );
            session.receive("", buf).unwrap()
        };
        let target = "0123456789abcdef0123456789abcdef";
        assert!(
            matches!(&decode(&samples["direct"])[..],[Payload::Message{message:14,document:Some(doc),..}] if doc==target)
        );
        let mut msg = samples["retrieve"].clone();
        assert_eq!(
            retrieve(target)[1]["retrieve"]["v"],
            msg["dt"][1]["retrieve"]["v"]
        );
        for original in [None, Some(samples["direct"].to_string())] {
            if let Some(o) = original {
                msg["dt"][1]["retrieve"]["m"] = json!(o);
            }
            assert!(
                matches!(&decode(&msg)[..],[Payload::Retrieve{message:14,target:doc}] if doc==target)
            );
        }
        for invalid in [
            json!([{"retrieve":{"v":"14"}}]),
            json!([{"retrieve":{"v":target,"m":samples["mention"].to_string()}}]),
            json!([{"retrieve":{"v":target}},{"txt":"extra"}]),
            json!([{"retrieve":{"v":target},"file2":{}}]),
            json!([{"retrieve":{"v":target}},{"retrieve":{"v":target}}]),
        ] {
            msg["dt"] = invalid;
            assert!(decode(&msg).is_empty());
        }
        msg = samples["retrieve"].clone();
        msg["type"] = json!("0");
        assert!(decode(&msg).is_empty());
        let frame = group::document(
            &format!("nwt:{}", "f".repeat(32)),
            17,
            samples["mention"]["dt"].clone(),
            samples["mention"]["id"].as_str().unwrap(),
        );
        session.info.groups = true;
        let recall = group::document(
            &format!("nwt:{}", "f".repeat(32)),
            18,
            retrieve(target),
            samples["retrieve"]["id"].as_str().unwrap(),
        );
        assert!(
            matches!(&session.receive("",recall).unwrap()[..],[Payload::Group(g)] if matches!(&g.body,group::Body::Retrieve(id) if id==target))
        );
        assert!(
            matches!(&session.receive("",frame).unwrap()[..],[Payload::Group(g)] if matches!(&g.body,group::Body::Message(17,Some(_),parts) if parts==&[Part::Text("@测试成员 QG015".into())]))
        );
    }

    // Structure observed in a disposable Classic 3.4.3055 profile with IPMsg
    // disabled. The fixture contains only synthetic identifiers and names.
    #[test]
    fn classic_handshake_and_live_card_changes() {
        let fixture = include_str!("../tests/fixtures/nwt-3055-profile.xml").trim();
        let fixture = roxmltree::Document::parse(fixture).unwrap();
        let expected = fixture.root_element();
        let uid = "b".repeat(32);
        let [mut ours, ready] = hello(&uid, "A & B", "部门/测试", 9013);
        transform(&mut ours[8..], false);
        let sent = roxmltree::Document::parse(std::str::from_utf8(&ours[8..]).unwrap()).unwrap();
        let actual = sent.root_element();
        let names = |node: Node| {
            node.descendants()
                .filter(Node::is_element)
                .map(|n| n.tag_name().name().to_owned())
                .collect::<Vec<_>>()
        };
        assert_eq!(names(actual), names(expected));
        assert_eq!(
            child(child(actual, "INFO").unwrap(), "USER_FACE")
                .unwrap()
                .attribute("id"),
            Some("0")
        );
        assert_eq!(
            field(child(actual, "NET").unwrap(), "FILE_TRAN_TCP_PORT"),
            Some("13603")
        );
        let mut session = Session::default();
        let change = |value: &str| encode(1001, format!("<STATUS>{value}</STATUS>"));
        assert!(session.receive(&uid, change("1")).unwrap().is_empty());
        let body = expected
            .children()
            .filter(Node::is_element)
            .map(|e| &fixture.input_text()[e.range()])
            .collect::<String>();
        assert!(
            session
                .receive(&uid, encode(1000, body))
                .unwrap()
                .is_empty()
        );
        assert!(
            matches!(&session.receive(&uid,ready).unwrap()[..],[Payload::Profile{ name,department,chat:true,port:Some(9013),info }] if name=="测试设备" && department=="总部/设计/一组" && info.folder_port==Some(9014) && info.status==Some(NativeStatus::Available))
        );
        for (id, state) in [
            ("1", NativeStatus::Busy),
            ("2", NativeStatus::Meeting),
            ("3", NativeStatus::Away),
            ("0", NativeStatus::Available),
        ] {
            assert!(
                matches!(&session.receive(&uid,change(id)).unwrap()[..],[Payload::Profile{info,..}] if info.status==Some(state))
            );
            assert!(session.receive(&uid, change(id)).unwrap().is_empty());
        }
        assert!(session.receive(&uid, change("9")).unwrap().is_empty());
        let patch = encode(
            1003,
            r#"<SIGN>设计 &amp; 研发</SIGN><USER_FACE id="123">aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa</USER_FACE><STATUS>1</STATUS>"#.into(),
        );
        assert!(
            matches!(&session.receive(&uid,patch).unwrap()[..],[Payload::Profile{info,department,..}] if department=="总部/设计/一组" && info.signature=="设计 & 研发" && info.custom_avatar && info.status==Some(NativeStatus::Busy))
        );
        for dept in ["总部 / 研发 / 平台", "总部//平台", "总部/研发/平台/第四层"]
        {
            let patch = encode(
                1003,
                format!("<NAME>新设备</NAME><DEPARTMENT>{dept}</DEPARTMENT>"),
            );
            assert!(
                matches!(&session.receive(&uid,patch).unwrap()[..],[Payload::Profile{name,department,..}] if name=="新设备" && department=="总部/研发/平台")
            );
        }
        let reset = encode(1003, r#"<SIGN/><DEPARTMENT/><USER_FACE id="0"/>"#.into());
        assert!(
            matches!(&session.receive(&uid,reset).unwrap()[..],[Payload::Profile{info,department,..}] if department.is_empty() && info.signature.is_empty() && !info.custom_avatar && info.status==Some(NativeStatus::Busy))
        );
    }

    #[test]
    fn legacy_fixture_and_session_gates() {
        let mut old=hex::decode("0000003d000003ed69e9b754d98ba061ca62f3adf3e714e4f8ca7b8a5b67be1474f62a31bc582f40429761ace28e52eea8324cf6624946ba5f41434b3e").unwrap();
        let mut s = Session::default();
        let uid = "b".repeat(32);
        assert!(s.receive(&uid, old.clone()).unwrap().is_empty());
        let [card, ready] = hello(&uid, "A & B", "开发 / 一组", 41234);
        assert!(s.receive(&uid, ready).unwrap().is_empty());
        assert!(
            matches!(&s.receive(&uid,card).unwrap()[..],[Payload::Profile{port:Some(41234),name,department,..}] if name=="A & B" && department=="开发/一组")
        );
        assert_eq!(
            s.receive(&uid, old.clone()),
            Ok(vec![Payload::Ack { ack: 123 }])
        );
        transform(&mut old[8..], false);
        assert_eq!(
            &old[8..],
            b"<X_SEND_MSG_ACK><MSG_ID>123</MSG_ID></X_SEND_MSG_ACK>"
        );
        assert!(
            s.receive(&uid, hello(&"a".repeat(32), "", "", 0)[1].clone())
                .is_err()
        );
        assert!(s.receive(&uid, vec![0; 7]).is_err());
    }
    #[test]
    fn profile_updates_and_disabled_features() {
        let mut s = Session::default();
        let uid = "a".repeat(32);
        let [card, ready] = hello(&uid, "小林", "一级/二级", 80);
        let text = message(12, json!({"txt":"早上好"}));
        assert!(s.receive(&uid, card).unwrap().is_empty());
        assert!(s.receive(&uid, text.clone()).unwrap().is_empty());
        assert!(matches!(
            &s.receive(&uid, ready).unwrap()[..],
            [Payload::Profile { port: None, .. }]
        ));
        assert!(
            matches!(&s.receive(&uid,encode(1003,"<INFO><NAME>林工</NAME><DEPARTMENT>总部/研发/平台</DEPARTMENT></INFO>".into())).unwrap()[..],
            [Payload::Profile{name,department,..}] if name=="林工"&&department=="总部/研发/平台")
        );
        let unadvertised=encode(1000,"<INFO><NAME>林工</NAME></INFO><NET><FILE_TRAN_TCP_PORT>5555</FILE_TRAN_TCP_PORT></NET>".into());
        assert!(matches!(
            &s.receive(&uid, unadvertised).unwrap()[..],
            [Payload::Profile {
                chat: false,
                port: None,
                ..
            }]
        ));
        assert!(s.receive(&uid, text).unwrap().is_empty());
        assert!(s.receive(&uid, receipt(12)).unwrap().is_empty());
        assert_eq!(
            s.receive(&uid, encode(1017, String::new())),
            Ok(vec![Payload::Quit])
        );
    }

    #[test]
    fn reject_hidden_messages_and_protected_files() {
        let mut s = Session {
            chat: true,
            sent: true,
            port: Some(43333),
            ..Default::default()
        };
        let json =
            escape(&json!({"app":"shiyeline","type":"0","dt":[{"txt":"hello"}]}).to_string());
        let private = encode(
            1004,
            format!("<MSG_ID>8</MSG_ID><MSG>{json}</MSG><HIDE_RECORD>1</HIDE_RECORD>"),
        );
        assert!(s.receive("", private).unwrap().is_empty());
        for extra in ["<PWD>locked</PWD>", "<OFFLINE>1</OFFLINE>"] {
            let packet = encode(
                1009,
                format!(
                    "<TASK_ID>4</TASK_ID><FILE_ID>5</FILE_ID><NAME>a</NAME><SIZE>32</SIZE>{extra}"
                ),
            );
            assert!(s.receive("", packet).unwrap().is_empty());
        }
        let mut malformed = receipt(76);
        malformed[3] ^= 1;
        assert!(s.receive("", malformed).is_err());
    }

    #[test]
    fn supported_parts_only() {
        let mut s = Session {
            sent: true,
            chat: true,
            ..Default::default()
        };
        let raw = |dt: Value| {
            encode(
                1004,
                format!(
                    "<MSG_ID>3</MSG_ID><MSG>{}</MSG>",
                    escape(&json!({"app":"shiyeline","type":1,"dt":dt}).to_string())
                ),
            )
        };
        assert_eq!(
            s.receive(
                "",
                raw(json!([{"txt":"Hi "},{"fmt":"br"},{"link":{"href":"https://test.local"}}]))
            )
            .unwrap(),
            [Payload::Message {
                message: 3,
                document: None,
                parts: vec![Part::Text("Hi \nhttps://test.local".into())]
            }]
        );
        assert_eq!(
            s.receive(
                "",
                raw(json!([{"txt":{"t":"normal","v":"「同事：@李川 资料」\r收到\r\n谢谢"}}]))
            )
            .unwrap(),
            [Payload::Message {
                message: 3,
                document: None,
                parts: vec![Part::Text("「同事：@李川 资料」\n收到\n谢谢".into())]
            }]
        );
        let picture = json!({"img":{"t":"feihu","v":"4|0123456789abcdef0123456789abcdef"}});
        for invalid in [
            json!([{"txt":"前文"},picture,picture]),
            json!([{"txt":"x".repeat(3000)},picture,{"txt":"x".repeat(2000)}]),
            json!([{"txt":"前文"},{"img":{"t":"feihu","v":"bad"}}]),
        ] {
            assert!(s.receive("", raw(invalid)).unwrap().is_empty());
        }
        for bad in [
            json!({"img":{"t":"feihu","v":"1|00"}}),
            json!({"retrieve":true}),
            json!({"url":"file:///xxx"}),
        ] {
            assert!(s.receive("", message(2, bad)).unwrap().is_empty())
        }
    }
}
#[test]
fn classic_replays_folders_between_binary_profile_and_ready() {
    let uid = "a".repeat(32);
    let [mut card, ready] = hello(&uid, "Lab", "研发", 9014);
    transform(&mut card[8..], false);
    let pos = card.windows(9).position(|b| b == b"<CORP_ID>").unwrap() + 9;
    card[pos] = 1;
    transform(&mut card[8..], true);
    let mut s = Session::default();
    assert!(s.receive(&uid, card).unwrap().is_empty());
    let b=encode(1013,r"<TASK_ID>abc</TASK_ID><FOLDER_NAME>D:\private\文件夹</FOLDER_NAME><FOLDER_SIZE>3</FOLDER_SIZE><MAX_ITEM_PATH>8</MAX_ITEM_PATH><MAX_ITEM_SIZE>3</MAX_ITEM_SIZE><OFFLINE>0</OFFLINE>".into());
    for _ in 0..2 {
        assert!(s.receive(&uid, b.clone()).unwrap().is_empty());
    }
    assert!(
        matches!(&s.receive(&uid,ready).unwrap()[..],[Payload::Profile{..},Payload::Folder(o)] if o.name=="文件夹")
    );
}

#[test]
fn folder_control_is_separate_and_requires_capability() {
    let mut session = Session::default();
    let uid = "c".repeat(32);
    let [card, ready] = hello(&uid, "Lab", "", 9014);
    let offer = FolderOffer {
        task: "test-id".into(),
        name: "项目 & 样本".into(),
        size: 4,
        max_file: 4,
        max_path: 12,
    };
    let b = folder_offer(&offer);
    assert_eq!(&b[4..8], &1013u32.to_be_bytes());
    assert!(session.receive(&uid, b.clone()).unwrap().is_empty());
    session.receive(&uid, card).unwrap();
    session.receive(&uid, ready).unwrap();
    assert_eq!(
        session.receive(&uid, b.clone()).unwrap(),
        [Payload::Folder(offer.clone())]
    );
    for (receiver, op, code) in [(true, 2, 1015u32), (true, 3, 1015), (false, 1, 1014)] {
        let message = folder_op(&offer.task, receiver, op);
        assert_eq!(&message[4..8], &code.to_be_bytes());
        assert_eq!(
            session.receive(&uid, message).unwrap(),
            [Payload::FolderOp {
                task: offer.task.clone(),
                from_receiver: receiver,
                op
            }]
        );
    }
    let bad = FolderOffer {
        max_file: 5,
        ..offer
    };
    assert!(
        session
            .receive(&uid, folder_offer(&bad))
            .unwrap()
            .is_empty()
    );
    session.info.folder_port = None;
    assert!(!session.supports(&b, true));
    assert!(session.receive(&uid, b).unwrap().is_empty());
}
