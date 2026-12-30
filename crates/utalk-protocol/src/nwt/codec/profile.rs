use super::*;

// Classic 3.4.3055 disconnects after the compact handshake. Retain the
// complete field set, including empty entries for unsupported features.
pub fn hello(uid: &str, name: &str, department: &str, port: u16) -> [Vec<u8>; 2] {
    hello_card(uid, name, department, port, &OwnCard::default())
}
fn card_fields(name: &str, department: &str, card: &OwnCard) -> String {
    let (name, department, sign) = (escape(name), escape(department), escape(&card.signature));
    let (id, hash) = card
        .image
        .as_ref()
        .map(|(id, hash, _)| (*id, hex::encode_upper(hash)))
        .unwrap_or_default();
    let status = card.status;
    let active_send = u8::from(card.active_send);
    format!(
        "<NAME>{name}</NAME><GROUP>Default</GROUP><CORPORATION></CORPORATION><DEPARTMENT>{department}</DEPARTMENT>\
        <SEX>0</SEX><POST></POST><TEL></TEL><MOBILE></MOBILE><EMAIL></EMAIL>\
        <SIGN>{sign}</SIGN><SYS_FACE>0</SYS_FACE><USER_FACE id=\"{id}\">{hash}</USER_FACE>\
        <STATUS>{status}</STATUS><ACTIVE_SEND>{active_send}</ACTIVE_SEND><ONLINE_POPUP>0</ONLINE_POPUP>\
        <HIDE_IP>0</HIDE_IP><COLOR_NAME>0</COLOR_NAME><SORT_NAME>0</SORT_NAME><DECORATE_NAME>0</DECORATE_NAME>"
    )
}
pub fn changed_card(name: &str, department: &str, card: &OwnCard) -> Vec<u8> {
    encode(1003, card_fields(name, department, card))
}
pub fn hello_card(
    uid: &str,
    name: &str,
    department: &str,
    port: u16,
    card: &OwnCard,
) -> [Vec<u8>; 2] {
    let fields = card_fields(name, department, card);
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let folders = if port == 0 { "" } else { "2:1" };
    let files = if port == 0 { "" } else { "1" };
    // The one listener also accepts reverse streams for files and folders:
    // it tells a kind 100 hello from a kind 1 request by the first frame.
    let port = port.swap_bytes();
    [
        encode(
            1000,
            format!(
                "<FEATURE><MAJOR>3</MAJOR><MINOR>4</MINOR><BUILD>3055</BUILD><APP>1</APP>\
                 <MSG>2:1</MSG><FILE_TRAN>{files}</FILE_TRAN><FOLDER_TRAN>{folders}</FOLDER_TRAN>\
                 <REMOTE_ASSISTANCE></REMOTE_ASSISTANCE><FILE_SHARE></FILE_SHARE>\
                 <QGROUP>2:1</QGROUP><QGROUP_MSG>2:1</QGROUP_MSG><QGROUP_FILE></QGROUP_FILE>\
                 <QGROUP_FOLDER></QGROUP_FOLDER><OFFLINE_MSG>1</OFFLINE_MSG><OFFLINE_FILE>1</OFFLINE_FILE>\
                 <LAN_UPDATE></LAN_UPDATE><HIDE_RECORD>1</HIDE_RECORD></FEATURE>\
                 <INFO><CORP_ID>{uid}</CORP_ID><CORP_TIME>{now}</CORP_TIME>{fields}</INFO>\
                 <NET><FILE_TRAN_TCP_PORT>{port}</FILE_TRAN_TCP_PORT><FILE_TRAN_ENET_PORT>0</FILE_TRAN_ENET_PORT>\
                 <FOLDER_TRAN_TCP_PORT>{port}</FOLDER_TRAN_TCP_PORT><FOLDER_TRAN_ENET_PORT>0</FOLDER_TRAN_ENET_PORT>\
                 <FILE_TRAN_TCP_REVERSE_PORT>{port}</FILE_TRAN_TCP_REVERSE_PORT><FILE_TRAN_ENET_REVERSE_PORT>0</FILE_TRAN_ENET_REVERSE_PORT>\
                 <FOLDER_TRAN_TCP_REVERSE_PORT>{port}</FOLDER_TRAN_TCP_REVERSE_PORT><FOLDER_TRAN_ENET_REVERSE_PORT>0</FOLDER_TRAN_ENET_REVERSE_PORT>\
                 <LAN_UPDATE_HTTP_PORT>0</LAN_UPDATE_HTTP_PORT></NET>"
            ),
        ),
        encode(1018, format!("<USER_ID>{uid}</USER_ID><PARAM>0</PARAM>")),
    ]
}

/// Protocol versions listed in a `<FEATURE>` value such as `2:1`.
///
/// Classic 3.4.3055 (FUN_005b9da0) splits the value on `:`, converts each
/// token like `_wtoi` and keeps only non-zero results, dropping a repeat of
/// the previous value. A feature counts as present when the list is not
/// empty. Where 3.4.3055 checks a version it reads the first entry, the
/// highest one a peer writes. See docs/compatibility.md.
pub fn capability_versions(value: &str) -> Vec<u32> {
    let mut versions = Vec::new();
    for token in value.split(':').take(16) {
        let token = token.trim_start();
        let token = token.strip_prefix('+').unwrap_or(token);
        let digits = token.bytes().take_while(u8::is_ascii_digit).count();
        let Ok(v) = token[..digits.min(9)].parse::<u32>() else {
            continue;
        };
        if v != 0 && versions.last() != Some(&v) {
            versions.push(v);
        }
    }
    versions
}

pub(super) fn status(node: Node) -> Option<NativeStatus> {
    Some(match field(node, "STATUS")?.trim() {
        "0" => NativeStatus::Available,
        "1" => NativeStatus::Busy,
        "2" => NativeStatus::Meeting,
        "3" => NativeStatus::Away,
        _ => return None,
    })
}

/// `ACTIVE_SEND` as 3.4.3055 reads it (FUN_00669cc0, FUN_00660e40): an
/// `atoi`-style integer, non-zero meaning the peer takes pushed files.
fn flag(value: &str) -> bool {
    let value = value.trim_start();
    let digits = value
        .strip_prefix(['+', '-'])
        .unwrap_or(value)
        .bytes()
        .take_while(u8::is_ascii_digit);
    digits.clone().any(|b| b != b'0')
}

pub(super) fn update_profile(card: &mut NativeInfo, info: Node) {
    if child(info, "STATUS").is_some() {
        card.status = status(info);
    }
    if let Some(value) = child(info, "ACTIVE_SEND") {
        card.active_send = flag(value.text().unwrap_or_default());
    }
    if let Some(sign) = child(info, "SIGN") {
        let value = sign.text().unwrap_or_default().trim();
        if value.chars().count() <= 256 && !value.chars().any(char::is_control) {
            card.signature = value.to_owned();
        }
    }
    // Resolve the photo only on an explicit request, from the active
    // peer's own file service. Never follow a path supplied by a card.
    if let Some(face) = child(info, "USER_FACE") {
        card.avatar = face.attribute("id").and_then(number).zip(
            face.text()
                .filter(|s| s.len() == 32)
                .and_then(|s| hex::decode(s).ok()?.try_into().ok()),
        );
        card.custom_avatar = card.avatar.is_some();
    }
}

pub(super) fn sanitize_company_id(body: &mut [u8]) {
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
