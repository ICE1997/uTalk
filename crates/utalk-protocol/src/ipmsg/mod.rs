//! Wire format and capability negotiation for IP Messenger compatible clients.
//! All delimiters are parsed as bytes, before interpreting legacy text.
mod files;
use super::{
    Body, Charset, Client, Codec, Error, MAX_PACKET, Packet, Presence, Quote, nwt, valid_id,
};
use encoding_rs::GBK;
const SEND_CHECK: u32 = 0x100;
const UTF8: u32 = 0x0080_0000;
const CAP_UTF8: u32 = 0x0100_0000;
const ENCRYPT: u32 = 0x0040_0000;
const ATTACH: u32 = 0x0020_0000;
const CLIPBOARD: u32 = 0x0800_0000;
const SECRET: u32 = 0x200;
/// uTalk's own commands. Sent only to peers that announced them.
const SPACE: u32 = 246;
const REVERSE: u32 = 247;

/// 内网通 3.4.3055 (FUN_005b30b0) drops every IPMsg packet whose version
/// field reads `@shiyeline` from its first `@`: that keeps another 内网通
/// off its 飞鸽 list, so the two talk natively only. 飞鸽 reads the version
/// as the number 1. See docs/compatibility.md.
const SHIYELINE: &[u8] = b"1@shiyeline";

/// Mark an encoded packet the way 内网通 marks its own.
pub fn shiyeline(packet: Vec<u8>) -> Result<Vec<u8>, Error> {
    let rest = packet.strip_prefix(b"1:").ok_or(Error::Invalid)?;
    let mut tagged = Vec::with_capacity(SHIYELINE.len() + 1 + rest.len());
    tagged.extend_from_slice(SHIYELINE);
    tagged.push(b':');
    tagged.extend_from_slice(rest);
    if tagged.len() > MAX_PACKET {
        return Err(Error::TooLong);
    }
    Ok(tagged)
}

pub fn encodable(text: &str, charset: Charset) -> bool {
    !text.contains('\0') && (charset == Charset::Utf8 || legacy(text).is_ok())
}

#[derive(Clone)]
pub struct IpMsg {
    transfers: bool,
    node: Option<String>,
    fingerprint: Option<String>,
    user: String,
    host: String,
}

fn number(field: &[u8]) -> Result<u64, Error> {
    if !field.iter().all(u8::is_ascii_digit) {
        return Err(Error::Invalid);
    }
    std::str::from_utf8(field)
        .ok()
        .and_then(|s| s.parse().ok())
        .ok_or(Error::Invalid)
}

fn decode_text(raw: &[u8], charset: Charset) -> Result<String, Error> {
    match charset {
        Charset::Utf8 => String::from_utf8(raw.to_vec()).map_err(|_| Error::Encoding),
        Charset::Gbk => GBK
            .decode_without_bom_handling_and_without_replacement(raw)
            .map(|s| s.into_owned())
            .ok_or(Error::Encoding),
    }
}

fn legacy(s: &str) -> Result<Vec<u8>, Error> {
    let (bytes, _, errors) = GBK.encode(s);
    if errors {
        return Err(Error::Encoding);
    }
    Ok(bytes.into_owned())
}

fn field(s: &str) -> bool {
    !s.is_empty() && s.len() <= 255 && !s.chars().any(char::is_control)
}

impl IpMsg {
    pub fn new(user: &str, host: &str) -> Result<Self, Error> {
        for s in [user, host] {
            if !field(s) || s.contains(':') || !encodable(s, Charset::Gbk) {
                return Err(Error::Invalid);
            }
        }
        Ok(Self {
            transfers: false,
            node: None,
            fingerprint: None,
            user: user.into(),
            host: host.into(),
        })
    }

    pub fn with_key(mut self, key: [u8; 32]) -> Self {
        self.fingerprint = Some(key.iter().map(|b| format!("{b:02x}")).collect());
        self
    }
    pub fn with_node(mut self, node: Option<String>) -> Result<Self, Error> {
        if node.as_deref().is_some_and(|v| !valid_id(v)) {
            return Err(Error::Invalid);
        }
        self.node = node;
        Ok(self)
    }

    pub fn enable_transfers(mut self) -> Self {
        self.transfers = true;
        self
    }

    pub fn validate_nick(s: &str) -> Result<(), Error> {
        if !field(s.trim())
            || s.chars().any(char::is_control)
            || s.chars().count() > 24
            || legacy(s).is_err()
        {
            return Err(Error::Nickname);
        }
        Ok(())
    }
}

impl Codec for IpMsg {
    fn decode(&self, bytes: &[u8]) -> Result<Packet, Error> {
        if bytes.len() > MAX_PACKET {
            return Err(Error::TooLong);
        }
        let mut parts = bytes.splitn(6, |b| *b == b':');
        let mut next = || parts.next().ok_or(Error::Invalid);
        // uTalk marks its presence like 内网通 does while it runs 内网通
        // discovery; its extension lines still tell it apart below.
        let tagged = match next()? {
            b"1" => false,
            tag if tag.eq_ignore_ascii_case(SHIYELINE) => true,
            _ => return Err(Error::Unsupported),
        };
        let mut client = if tagged { Client::Nwt } else { Client::IpMsg };
        let id = number(next()?)?;
        let user_bytes = next()?;
        let host_bytes = next()?;
        let cmd = u32::try_from(number(next()?)?).map_err(|_| Error::Invalid)?;
        let mode = cmd & 255;
        let data = next()?;
        let mut extra = data.split(|b| *b == 0);
        let first = extra.next().unwrap_or_default();
        let encoding = if cmd & UTF8 != 0 {
            Charset::Utf8
        } else {
            Charset::Gbk
        };
        let mut user = decode_text(user_bytes, encoding)?;
        let mut host = decode_text(host_bytes, encoding)?;
        let mut replies = false;
        let mut folders = false;
        let mut resume = false;
        let mut reverse = false;
        let mut room_folders = false;
        let mut node = None;
        let mut secure = false;
        let mut fingerprint = None;
        let mut spaces = false;
        let mut nwt_uid = None;
        let body = match mode {
            1 | 3 | 4 => {
                let kind = match mode {
                    1 => Presence::Entry,
                    3 => Presence::Answer,
                    _ => Presence::Absence,
                };
                let mut nick = decode_text(first, encoding)?;
                let mut group = decode_text(extra.next().unwrap_or_default(), encoding)?;
                // Only the device ID has a defined meaning here. Ignore any further vendor fields.
                let tail = extra.next();
                // 内网通 puts its device ID here; uTalk its extension lines.
                if tagged && tail.is_some_and(|t| t.starts_with(b"\n")) {
                    client = Client::IpMsg;
                }
                if client == Client::Nwt && matches!(mode, 1 | 3) {
                    nwt_uid = tail.and_then(nwt::device_id);
                }
                if cmd & CAP_UTF8 != 0
                    && let Some(ext) = tail.and_then(|b| b.strip_prefix(b"\n"))
                {
                    for line in std::str::from_utf8(ext)
                        .map_err(|_| Error::Encoding)?
                        .lines()
                    {
                        if let Some((key, value)) = line.split_once(':')
                            && field(value)
                        {
                            match key {
                                "UN" => user = value.into(),
                                "HN" => host = value.into(),
                                "NN" => nick = value.into(),
                                "GN" => group = value.into(),
                                "UT" if client == Client::IpMsg => {
                                    let has = |cap| value.split(',').any(|v| v == cap);
                                    replies = has("reply/1");
                                    resume = has("resume/1");
                                    reverse = has("reverse/1");
                                    room_folders = has("room-folder/1");
                                    folders = has("folder/1");
                                    secure = has("secure/1");
                                    spaces = has("room/1");
                                }
                                "UK" if value.len() == 64
                                    && value.bytes().all(|b| b.is_ascii_hexdigit()) =>
                                {
                                    fingerprint = Some(value.to_ascii_lowercase())
                                }
                                "UI" if valid_id(value) => node = Some(value.to_owned()),
                                _ => {}
                            }
                        }
                    }
                }
                if nick.is_empty() {
                    nick = user.clone()
                }
                if !field(&nick) || (!group.is_empty() && !field(&group)) {
                    return Err(Error::Invalid);
                }
                Body::Online { kind, nick, group }
            }
            2 => Body::Exit,
            SPACE if client == Client::IpMsg && cmd == (SPACE | UTF8 | SEND_CHECK) => {
                let data = decode_text(
                    first.strip_prefix(b"UT8:").ok_or(Error::Invalid)?,
                    Charset::Utf8,
                )?;
                let file = match extra.next() {
                    None | Some([]) => None,
                    Some(raw) => {
                        let mut files = files::parse(raw, Charset::Utf8)?;
                        if files.len() != 1 {
                            return Err(Error::Invalid);
                        }
                        files.pop()
                    }
                };
                Body::Space { data, file }
            }
            32 if cmd & (ENCRYPT | ATTACH | SECRET) == 0 && !first.is_empty() => {
                let content = decode_text(first, encoding)?.replace("\r\n", "\n");
                let receipt = cmd & SEND_CHECK != 0;
                // Unknown extensions leave an ordinary, readable message.
                if client == Client::IpMsg
                    && encoding == Charset::Utf8
                    && let Some(suffix) = extra.next().and_then(|b| b.strip_prefix(b"UTR1:"))
                    && let [direction, b':', seq @ ..] = suffix
                    && matches!(direction, b'0' | b'1')
                    && let Ok(packet) = number(seq)
                    && let Some((excerpt, text)) =
                        content.strip_prefix("> ").and_then(|s| s.split_once('\n'))
                    && !excerpt.is_empty()
                    && excerpt.chars().count() <= 120
                    && !text.trim().is_empty()
                {
                    Body::Reply {
                        content: text.into(),
                        quote: Quote {
                            packet,
                            mine: *direction == b'0',
                            excerpt: excerpt.into(),
                            local: None,
                        },
                        receipt,
                    }
                } else {
                    Body::Text { content, receipt }
                }
            }
            32 if cmd & (ENCRYPT | ATTACH | SECRET) == ATTACH => Body::Files {
                content: decode_text(first, encoding)?,
                files: files::parse(extra.next().ok_or(Error::Invalid)?, encoding)?,
                receipt: cmd & SEND_CHECK != 0,
            },
            96 if cmd & ENCRYPT == 0 => {
                let (packet, file, offset) = files::request(first)?;
                Body::GetFile {
                    packet,
                    file,
                    offset,
                }
            }
            REVERSE if client == Client::IpMsg && cmd == (REVERSE | UTF8) => {
                let raw = first.strip_prefix(b"UTV1:").ok_or(Error::Invalid)?;
                let (packet, file, ticket) = files::request(raw)?;
                if ticket == 0 {
                    return Err(Error::Invalid);
                }
                Body::Reverse {
                    packet,
                    file,
                    ticket,
                }
            }
            97 => Body::Release(number(first)?),
            230 if cmd == 230 && client == Client::IpMsg => {
                let (packet, file) = files::rejection(data)?;
                Body::RejectFile { packet, file }
            }
            33 => Body::Ack(number(first)?),
            _ => return Err(Error::Unsupported),
        };
        if !field(&user) || !field(&host) {
            return Err(Error::Invalid);
        }
        // Transfer extensions need the secure channel.
        let transfers = secure && cmd & ATTACH != 0;
        let charset = if cmd & CAP_UTF8 != 0 || encoding == Charset::Utf8 {
            Charset::Utf8
        } else {
            Charset::Gbk
        };
        Ok(Packet {
            nwt_uid,
            client,
            id,
            user,
            host,
            charset,
            body,
            files: cmd & ATTACH != 0,
            clipboard: cmd & CLIPBOARD != 0,
            replies,
            folders: folders && transfers,
            resume: resume && transfers,
            reverse: reverse && transfers,
            // Implies `folders`, `secure` and so a key: one flag to check.
            room_folders: room_folders && folders && spaces && transfers,
            fingerprint: if secure {
                Some(fingerprint.ok_or(Error::Invalid)?)
            } else {
                None
            },
            node: if spaces { node } else { None },
        })
    }

    fn encode(&self, id: u64, body: &Body, charset: Charset) -> Result<Vec<u8>, Error> {
        let (cmd, mut extra) = match body {
            Body::Online { kind, nick, group } => {
                Self::validate_nick(nick)?;
                if !group.is_empty() && !field(group) {
                    return Err(Error::Invalid);
                }
                let mode = match kind {
                    Presence::Entry => 1,
                    Presence::Answer => 3,
                    Presence::Absence => 4,
                };
                let ut = self
                    .node
                    .as_ref()
                    .map(|id| format!(",room/1\nUI:{id}"))
                    .unwrap_or_default();
                let security = self
                    .fingerprint
                    .as_ref()
                    .map(|k| {
                        let folder = if self.transfers {
                            ",folder/1,resume/1,reverse/1,room-folder/1"
                        } else {
                            ""
                        };
                        format!(",secure/1{folder}{ut}\nUK:{k}")
                    })
                    .unwrap_or(ut);
                let mut extra = legacy(&format!("{nick}\0{group}\0"))?;
                extra.extend_from_slice(
                    format!(
                        "\nUN:{}\nHN:{}\nNN:{nick}\nGN:{group}\nUT:reply/1{security}\n",
                        self.user, self.host
                    )
                    .as_bytes(),
                );
                (
                    mode | CAP_UTF8
                        | if self.transfers {
                            ATTACH | CLIPBOARD
                        } else {
                            0
                        },
                    extra,
                )
            }
            Body::Files {
                content,
                files,
                receipt,
            } => {
                if content.contains('\0') || files.is_empty() || files.len() > 32 {
                    return Err(Error::Invalid);
                }
                let mut data = match charset {
                    Charset::Utf8 => content.as_bytes().to_vec(),
                    Charset::Gbk => legacy(content)?,
                };
                data.push(0);
                for file in files {
                    data.extend(files::encode(file, charset)?);
                }
                let flags = if charset == Charset::Utf8 { UTF8 } else { 0 };
                (
                    32 | ATTACH | flags | if *receipt { SEND_CHECK } else { 0 },
                    data,
                )
            }
            Body::Space { data, file } => {
                if charset != Charset::Utf8 || data.contains('\0') || self.node.is_none() {
                    return Err(Error::Invalid);
                }
                let mut buf = format!("UT8:{data}").into_bytes();
                if let Some(f) = file {
                    buf.push(0);
                    buf.extend(files::encode(f, charset)?);
                }
                (SPACE | UTF8 | SEND_CHECK, buf)
            }
            Body::GetFile {
                packet,
                file,
                offset,
            } => (
                96 | if charset == Charset::Utf8 { UTF8 } else { 0 },
                format!("{packet:x}:{file:x}:{offset:x}:").into_bytes(),
            ),
            Body::Reverse {
                packet,
                file,
                ticket,
            } => {
                if *ticket == 0 {
                    return Err(Error::Invalid);
                }
                (
                    REVERSE | UTF8,
                    format!("UTV1:{packet:x}:{file:x}:{ticket:x}:").into_bytes(),
                )
            }
            Body::RejectFile { packet, file } => {
                (230, format!("{packet:x}\0{file:x}").into_bytes())
            }
            Body::Release(packet) => (97, packet.to_string().into_bytes()),
            Body::Exit => (2, vec![]),
            Body::Ack(seq) => (33, seq.to_string().into_bytes()),
            Body::Reply {
                content,
                quote,
                receipt,
            } => {
                if content.trim().is_empty()
                    || content.contains('\0')
                    || quote.excerpt.contains(['\0', '\r', '\n'])
                    || quote.excerpt.is_empty()
                    || quote.excerpt.chars().count() > 120
                    || charset != Charset::Utf8
                {
                    return Err(Error::Invalid);
                }
                let text = format!(
                    "{}\0UTR1:{}:{}",
                    quote.plain(content),
                    u8::from(quote.mine),
                    quote.packet
                );
                (
                    32 | UTF8 | if *receipt { SEND_CHECK } else { 0 },
                    text.into_bytes(),
                )
            }
            Body::Text { content, receipt } => {
                if content.trim().is_empty() || content.contains('\0') {
                    return Err(Error::Invalid);
                }
                if content.len() > MAX_PACKET * 3 {
                    return Err(Error::TooLong);
                }
                let content = content.replace("\r\n", "\n");
                let cmd = 32 | if *receipt { SEND_CHECK } else { 0 };
                match charset {
                    Charset::Utf8 => (cmd | UTF8, content.into_bytes()),
                    Charset::Gbk => (cmd, legacy(&content)?),
                }
            }
        };
        // Identity fields use the packet's actual encoding. In particular,
        // CAP_UTF8 on a presence packet still leaves its legacy header in GBK.
        let header = format!("1:{id}:{}:{}:{cmd}:", self.user, self.host);
        let mut buf = if cmd & UTF8 != 0 || header.is_ascii() {
            header.into_bytes()
        } else {
            legacy(&header)?
        };
        buf.append(&mut extra);
        buf.push(0);
        if buf.len() > MAX_PACKET {
            return Err(Error::TooLong);
        }
        Ok(buf)
    }
}
