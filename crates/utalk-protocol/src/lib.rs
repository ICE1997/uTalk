//! Wire format and capability negotiation for IP Messenger compatible clients.
//! All delimiters are parsed as bytes, before interpreting legacy text.
mod files;
pub mod nwt;
use encoding_rs::GBK;
pub use files::FileMeta;
use serde::Serialize;
use thiserror::Error;

pub const MAX_PACKET: usize = 8192;
const SEND_CHECK: u32 = 0x100;
const UTF8: u32 = 0x0080_0000;
const CAP_UTF8: u32 = 0x0100_0000;
const ENCRYPT: u32 = 0x0040_0000;
const ATTACH: u32 = 0x0020_0000;
const CLIPBOARD: u32 = 0x0800_0000;
const SECRET: u32 = 0x200;

#[derive(Debug, Error, PartialEq)]
pub enum Error {
    #[error("无效的 IPMsg 报文")]
    Invalid,
    #[error("暂不支持该协议版本或消息类型")]
    Unsupported,
    #[error("字符编码错误，旧客户端仅支持 GBK")]
    Encoding,
    #[error("消息过长，报文最多 8192 字节")]
    TooLong,
    #[error("昵称须为 1 至 24 个可用 GBK 表示的字符，不能包含控制符")]
    Nickname,
    #[error("文件名不安全、过长或文件大小不受支持")]
    FileName,
}

#[derive(Debug, Clone, Copy, Serialize, serde::Deserialize, PartialEq, Eq)]
pub enum Client {
    #[serde(rename = "IPMsg")]
    IpMsg,
    #[serde(rename = "内网通")]
    Nwt,
}

#[derive(Debug, Clone, Copy, Serialize, serde::Deserialize, PartialEq, Eq)]
pub enum Charset {
    Gbk,
    Utf8,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Presence {
    Entry,
    Answer,
    Absence,
}

/// Direction is relative to the local endpoint. Never transmit a SQLite id.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Quote {
    pub packet: u64,
    pub mine: bool,
    pub excerpt: String,
    #[serde(skip)]
    pub local: Option<i64>,
}
impl Quote {
    pub fn excerpt(text: &str) -> String {
        text.replace(['\r', '\n'], " ").chars().take(120).collect()
    }
    pub fn plain(&self, body: &str) -> String {
        format!("> {}\n{}", self.excerpt, body)
    }
}

pub fn encodable(text: &str, charset: Charset) -> bool {
    !text.contains('\0') && (charset == Charset::Utf8 || legacy(text).is_ok())
}

#[derive(Debug, PartialEq)]
pub enum Body {
    Online {
        kind: Presence,
        nick: String,
        group: String,
    },
    Exit,
    Reply {
        content: String,
        quote: Quote,
        receipt: bool,
    },
    Text {
        content: String,
        receipt: bool,
    },
    Files {
        content: String,
        files: Vec<FileMeta>,
        receipt: bool,
    },
    Space {
        data: String,
        file: Option<FileMeta>,
    },
    GetFile {
        packet: u64,
        file: u32,
        offset: u64,
    },
    RejectFile {
        packet: u64,
        file: u32,
    },
    Release(u64),
    Ack(u64),
}

#[derive(Debug, PartialEq)]
pub struct Packet {
    pub nwt_uid: Option<String>,
    pub client: Client,
    pub id: u64,
    pub user: String,
    pub host: String,
    pub charset: Charset,
    pub body: Body,
    pub files: bool,
    pub clipboard: bool,
    pub replies: bool,
    pub folders: bool,
    pub resume: bool,
    pub node: Option<String>,
    pub fingerprint: Option<String>,
}

/// New dialects can map their frames to the same domain events.
pub trait Codec: Send + Sync {
    fn decode(&self, bytes: &[u8]) -> Result<Packet, Error>;
    fn encode(&self, id: u64, body: &Body, charset: Charset) -> Result<Vec<u8>, Error>;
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

pub fn valid_id(s: &str) -> bool {
    s.len() == 32
        && s.bytes()
            .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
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
        let client = match next()? {
            b"1" => Client::IpMsg,
            tag if tag.eq_ignore_ascii_case(b"1@shiyeline") => Client::Nwt,
            _ => return Err(Error::Unsupported),
        };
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
                                    replies = value.split(',').any(|v| v == "reply/1");
                                    resume = value.split(',').any(|v| v == "resume/1");
                                    folders = value.split(',').any(|v| v == "folder/1");
                                    secure = value.split(',').any(|v| v == "secure/1");
                                    spaces = value.split(',').any(|v| v == "room/1");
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
            246 if client == Client::IpMsg && cmd == (246 | UTF8 | SEND_CHECK) => {
                let data = decode_text(
                    first.strip_prefix(b"UT8:").ok_or(Error::Invalid)?,
                    Charset::Utf8,
                )?;
                let file = match extra.next() {
                    None | Some([]) => None,
                    Some(raw) => {
                        let mut files = FileMeta::parse(raw, Charset::Utf8)?;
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
                files: FileMeta::parse(extra.next().ok_or(Error::Invalid)?, encoding)?,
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
            folders: folders && secure && cmd & ATTACH != 0,
            resume: resume && secure && cmd & ATTACH != 0,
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
                            ",folder/1,resume/1"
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
                    data.extend(file.encode(charset)?);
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
                    buf.extend(f.encode(charset)?);
                }
                (246 | UTF8 | SEND_CHECK, buf)
            }
            Body::GetFile {
                packet,
                file,
                offset,
            } => (
                96 | if charset == Charset::Utf8 { UTF8 } else { 0 },
                format!("{packet:x}:{file:x}:{offset:x}:").into_bytes(),
            ),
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
