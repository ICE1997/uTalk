//! Classic ENet documents. This legacy wire format does not authenticate a peer.
//! Protocol references and the independent v0.9.5 fixture are in docs/compatibility.md.
use crate::nwt as wire;
use roxmltree::Node;
use serde_json::{Value, json};
use utalk_domain::{NativeInfo, NativeStatus, OwnCard};
use uuid::Uuid;
use xtea::{
    Xtea,
    cipher::{Block, BlockCipherDecrypt, BlockCipherEncrypt, KeyInit},
};

pub mod cues;
pub mod group;
pub mod share;

pub const LIMIT: usize = 65536;

#[derive(Debug, Clone, PartialEq)]
pub enum Payload {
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
    /// A 1004 replayed from the sender's offline queue (OFFLINE 1), with its
    /// original MSG_TIME in seconds.
    Replay {
        message: u64,
        document: Option<String>,
        parts: Vec<Part>,
        sent_at: u64,
    },
    /// A 1004 sent in 密聊 mode (HIDE_RECORD 1): shown, never stored.
    Secret {
        message: u64,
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
    /// The receiver could not reach our file port. It asks us, the sender,
    /// to dial its reverse port and open with [`stream::file::hello`].
    ///
    /// [`stream::file::hello`]: crate::nwt::stream::file::hello
    ReverseFile {
        task: u64,
    },
    /// The folder sender could not reach our folder port. It asks us, the
    /// receiver, to dial its folder reverse port and open with
    /// [`stream::folder::reverse_hello`] naming this TASK_ID.
    ///
    /// [`stream::folder::reverse_hello`]: crate::nwt::stream::folder::reverse_hello
    ReverseFolder {
        task: String,
    },
    /// X_HEARTBEAT (1016) on an established session. Carries nothing but
    /// shows the session is alive.
    Heartbeat,
    /// X_SEND_FLASH_SCREEN (1007): the peer shook our window. No receipt.
    Shake,
    /// Receipts, typing, offline replay and file reminders. See [`cues`].
    Cue(cues::Cue),
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Part {
    Share(share::Attachment),
    Text(String),
    Image(Offer),
}
/// A face that 3.4.3055 sends as `{"img":{"t":"md5","v":...}}`: one of the
/// user's own saved faces, named by digest. uTalk draws it only when the
/// digest is in the imported library. It is not a [`Part`]: like built-in
/// faces it rides inside [`Part::Text`] as a [`faces`] token, so a face
/// between words keeps one text segment (and its segment number) as before.
///
/// [`faces`]: utalk_domain::faces
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Face {
    /// Lowercase 32-hex MD5 of the face file.
    pub digest: String,
    /// The `v` field as received.
    pub raw: String,
}
impl Face {
    /// Take the first 32-hex run of `v`.
    pub fn parse(raw: &str) -> Option<Self> {
        let digest = raw
            .split(|c: char| !c.is_ascii_hexdigit())
            .find(|run| run.len() == 32)?
            .to_ascii_lowercase();
        Some(Self {
            digest,
            raw: raw.to_owned(),
        })
    }
    pub fn token(&self) -> String {
        utalk_domain::faces::token(&self.digest).expect("parsed digest")
    }
}
/// A built-in face as 3.4.3055 sends it: `{"img":{"t":"sys","v":"101.gif"}}`,
/// the `Image` file name from its `Emotion\Emotion.xml`, drawn from
/// `<install>\Emotion\<v>`. A face uTalk cannot name goes as text.
pub fn face_part(digest: &str) -> Value {
    use utalk_domain::faces;
    match faces::file(digest) {
        Some(file) => json!({"img":{"t":"sys","v":file}}),
        None => {
            let text = faces::name(digest)
                .map_or_else(|| faces::FALLBACK.to_owned(), |n| format!("[{n}]"));
            json!({"txt":{"t":"normal","v":text}})
        }
    }
}
/// `dt` parts for outgoing text: normal text with faces as built-in images.
pub fn text_parts(text: &str) -> Value {
    use utalk_domain::faces::{Segment, split};
    Value::Array(
        split(text)
            .into_iter()
            .map(|segment| match segment {
                Segment::Text(t) => json!({"txt":{"t":"normal","v":t}}),
                Segment::Face(d) => face_part(d),
            })
            .collect(),
    )
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Offer {
    pub task: u64,
    pub fid: u64,
    pub name: String,
    pub size: u64,
    pub digest: Option<[u8; 16]>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct FolderOffer {
    pub task: String,
    pub name: String,
    pub size: u64,
    pub max_path: u64,
    pub max_file: u64,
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

pub fn command(data: &[u8]) -> Option<u32> {
    if !(8..=LIMIT).contains(&data.len()) || data[..4] != (data.len() as u32).to_be_bytes() {
        return None;
    }
    Some(u32::from_be_bytes(data[4..8].try_into().ok()?))
}

pub fn tag(code: u32) -> Option<&'static str> {
    Some(match code {
        1000 => "X_HANDSHARK",
        1001 => "X_CHANGE_STATUS",
        1002 => "X_CHANGE_SIGN",
        1003 => "X_CHANGE_INFO",
        1004 => "X_SEND_MSG",
        1005 => "X_SEND_MSG_ACK",
        1007 => "X_SEND_FLASH_SCREEN",
        1006 => "X_SEND_RECEIPT",
        1008 => "X_SEND_WRITTING",
        1009 => "X_SEND_FILE",
        1010 => "X_OPERATE_SEND_FILE",
        1011 => "X_OPERATE_RECV_FILE",
        1012 => "X_PROGRESS_RECV_FILE",
        1013 => "X_SEND_FOLDER",
        1014 => "X_OPERATE_SEND_FOLDER",
        1015 => "X_OPERATE_RECV_FOLDER",
        1016 => "X_HEARTBEAT",
        1017 => "X_QUIT",
        1018 => "X_READY",
        1019 => "X_REVERSE_FILE_REQ",
        1020 => "X_REVERSE_FOLDER_REQ",
        1022 => "X_OFFLINE_SEND_COMPLETED",
        1023 => "X_OFFLINE_DELETE",
        1024 | 1025 => "X_REMIND_FILE",
        5004 => "X_SHARE_DOWNLOAD_FILE",
        5005 => "X_SHARE_DOWNLOAD_FILE_RSP",
        5006 => "X_SHARE_DOWNLOAD_FOLDER",
        5007 => "X_SHARE_DOWNLOAD_FOLDER_RSP",
        3000..=3012 => group::TAGS[(code - 3000) as usize],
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
    raw(code, format!(r#"<{root} docver="1">{body}</{root}>"#))
}
fn raw(code: u32, doc: String) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(doc.len() + 8);
    bytes.extend(((doc.len() + 8) as u32).to_be_bytes());
    bytes.extend(code.to_be_bytes());
    bytes.extend(doc.as_bytes());
    transform(&mut bytes[8..], true);
    bytes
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

mod document;
mod folder;
#[cfg(test)]
mod legacy_tests;
mod profile;
mod session;
mod shake;
#[cfg(test)]
mod tests;

/// X_HEARTBEAT, written exactly as Windows Classic does (FUN_00674b50).
pub fn heartbeat() -> Vec<u8> {
    raw(1016, r#"<X_HEARTBEAT docver="1" />"#.into())
}

pub use document::{
    complete, direct_document, message, offer, operation, receipt, retrieve, reverse_file,
    secret_document,
};
pub use folder::{folder_offer, folder_op, reverse_folder};
pub use profile::{capability_versions, changed_card, hello, hello_card};
pub use session::Session;
pub use shake::shake;

use document::{content, delivered, file, rich_text};
use folder::parse_folder;
use profile::{sanitize_company_id, status};

#[cfg(feature = "test-fixtures")]
pub use document::mixed_fixture;

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("无效的内网通报文")]
pub struct MalformedFrame;

pub const MAX_TEXT: usize = 4096;
pub fn valid_text(s: &str) -> bool {
    !s.trim().is_empty()
        && utalk_domain::faces::visible_len(s) <= MAX_TEXT
        && s.chars().all(|ch| {
            matches!(ch, '\t' | '\r' | '\n')
                || (ch >= ' ' && !matches!(ch, '\u{fffe}' | '\u{ffff}'))
        })
}
