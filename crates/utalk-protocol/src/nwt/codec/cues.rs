//! Small direct-session documents found in 3.4.3055 (`BCC48A1B`). Command
//! numbers come from the encoder table at 0x009E9500 and the send wrappers.
//! Evidence and uTalk's handling are in docs/compatibility.md (2026-12-29).
use super::*;

/// A cue decoded from a direct Classic session. None of them changes a
/// message or a transfer by itself; the engine decides what to do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Cue {
    /// 1006 X_SEND_RECEIPT: the peer read our message MSG_ID.
    Read { message: u64 },
    /// 1004 X_SEND_MSG carried `<RECEIPT>` non-zero: the sender wants 1006
    /// once the message is read. 3.4.3055 itself always writes 0.
    ReceiptWanted { message: u64 },
    /// 1008 X_SEND_WRITTING. 3.4.3055 always writes TYPE 0 and ignores it.
    Typing { kind: u32 },
    /// 1022 X_OFFLINE_SEND_COMPLETED: the peer finished replaying the
    /// messages it queued while we were offline. Answer with 1023, same TYPE.
    OfflineSent { kind: u32 },
    /// 1023 X_OFFLINE_DELETE: the peer received our replay and asks us to
    /// drop the queue of this TYPE (0 messages, 1 files).
    OfflineDeleted { kind: u32 },
    /// 1024/1025 X_REMIND_FILE, sent after a file or folder transfer ends.
    RemindFile(RemindFile),
}

/// X_REMIND_FILE. 1024 carries `<GROUP>`, 1025 a group's `<GROUP_ID>`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemindFile {
    pub group: Option<String>,
    /// `<GROUP>` of 1024 as received; meaning not confirmed.
    pub flag: u32,
    /// `<FILE>`: 0 for a folder.
    pub file: bool,
    pub size: u64,
    pub name: String,
}

fn small(root: Node, key: &str) -> Option<u32> {
    let s = field(root, key).unwrap_or("0").trim();
    (s.len() <= 10 && s.bytes().all(|b| b.is_ascii_digit()))
        .then(|| s.parse().ok())
        .flatten()
}

fn plain(s: &str, limit: usize) -> Option<String> {
    let s = s.trim();
    (s.chars().count() <= limit && !s.chars().any(char::is_control)).then(|| s.to_owned())
}

/// The `<SIGN>` of 1002 X_CHANGE_SIGN, checked like the card's `<SIGN>`.
pub(super) fn signature(root: Node) -> Option<String> {
    plain(child(root, "SIGN")?.text().unwrap_or_default(), 256)
}

pub(super) fn parse(code: u32, root: Node) -> Option<Cue> {
    let message = || field(root, "MSG_ID").and_then(|s| number(s.trim()));
    Some(match code {
        1006 => Cue::Read {
            message: message()?,
        },
        1008 => Cue::Typing {
            kind: small(root, "TYPE")?,
        },
        1022 => Cue::OfflineSent {
            kind: small(root, "TYPE")?,
        },
        1023 => Cue::OfflineDeleted {
            kind: small(root, "TYPE")?,
        },
        1024 | 1025 => {
            let group = match code {
                1025 => {
                    let id = field(root, "GROUP_ID")?.trim();
                    Some(plain(id, 128).filter(|id| !id.is_empty())?)
                }
                _ => None,
            };
            let name = field(root, "FILE_NAME")?.rsplit(['\\', '/']).next()?;
            let size = field(root, "FILE_SIZE")?.trim();
            Cue::RemindFile(RemindFile {
                group,
                flag: if code == 1024 {
                    small(root, "GROUP")?
                } else {
                    0
                },
                file: small(root, "FILE")? != 0,
                size: (size.len() <= 20 && size.bytes().all(|b| b.is_ascii_digit()))
                    .then(|| size.parse().ok())
                    .flatten()?,
                name: plain(name, 260).filter(|n| !n.is_empty())?,
            })
        }
        _ => return None,
    })
}

/// 1004 `<RECEIPT>`: absent or 0 means no receipt is wanted.
pub(super) fn wants_receipt(root: Node) -> bool {
    small(root, "RECEIPT").is_some_and(|v| v != 0)
}

/// 1006, written as FUN_00676660 does.
pub fn read_receipt(message: u64) -> Vec<u8> {
    encode(1006, format!("<MSG_ID>{message}</MSG_ID>"))
}
/// 1008 with TYPE 0, the only value 3.4.3055 sends (FUN_0060dfb0).
pub fn typing() -> Vec<u8> {
    encode(1008, "<TYPE>0</TYPE>".into())
}
/// X_CHANGE_SIGN. 3.4.3055 has the encoder (FUN_0066eac0) but no caller: it sends a
/// signature change as 1003 X_CHANGE_INFO. Kept for tests and other builds.
pub fn change_sign(sign: &str) -> Vec<u8> {
    encode(1002, format!("<SIGN>{}</SIGN>", escape(sign)))
}
pub fn offline_sent(kind: u32) -> Vec<u8> {
    encode(1022, format!("<TYPE>{kind}</TYPE>"))
}
/// 1023, the answer to 1022 (FUN_0060c170 echoes the TYPE).
pub fn offline_deleted(kind: u32) -> Vec<u8> {
    encode(1023, format!("<TYPE>{kind}</TYPE>"))
}
pub fn remind_file(r: &RemindFile) -> Vec<u8> {
    let tail = format!(
        "<FILE>{}</FILE><FILE_SIZE>{}</FILE_SIZE><FILE_NAME>{}</FILE_NAME>",
        u8::from(r.file),
        r.size,
        escape(&r.name)
    );
    match &r.group {
        Some(id) => encode(1025, format!("<GROUP_ID>{}</GROUP_ID>{tail}", escape(id))),
        None => encode(1024, format!("<GROUP>{}</GROUP>{tail}", r.flag)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn live() -> Session {
        Session {
            chat: true,
            sent: true,
            ..Default::default()
        }
    }
    fn doc(code: u32, body: &str) -> Vec<u8> {
        encode(code, body.into())
    }

    #[test]
    fn cues_round_trip() {
        let mut s = live();
        let remind = RemindFile {
            group: None,
            flag: 1,
            file: true,
            size: 1 << 33,
            name: "报告 & 附件.zip".into(),
        };
        let grouped = RemindFile {
            group: Some(format!("nwt:{}", "f".repeat(32))),
            flag: 0,
            file: false,
            ..remind.clone()
        };
        for (bytes, want) in [
            (read_receipt(42), Cue::Read { message: 42 }),
            (typing(), Cue::Typing { kind: 0 }),
            (offline_sent(0), Cue::OfflineSent { kind: 0 }),
            (offline_deleted(1), Cue::OfflineDeleted { kind: 1 }),
            (remind_file(&remind), Cue::RemindFile(remind.clone())),
            (remind_file(&grouped), Cue::RemindFile(grouped.clone())),
        ] {
            assert_eq!(s.receive("", bytes).unwrap(), vec![Payload::Cue(want)]);
        }
    }

    #[test]
    fn receipt_flag_follows_the_message() {
        let mut s = live();
        let body =
            escape(r#"{"app":"shiyeline","type":"0","dt":[{"txt":{"t":"normal","v":"hi"}}]}"#);
        let with = |receipt: &str| {
            doc(
                1004,
                &format!(
                    "<MSG_ID>9</MSG_ID>{receipt}<MSG>{body}</MSG><HIDE_RECORD>0</HIDE_RECORD>"
                ),
            )
        };
        let events = s.receive("", with("<RECEIPT>1</RECEIPT>")).unwrap();
        assert!(matches!(events[0], Payload::Message { message: 9, .. }));
        assert_eq!(events[1], Payload::Cue(Cue::ReceiptWanted { message: 9 }));
        for none in [
            "",
            "<RECEIPT>0</RECEIPT>",
            "<RECEIPT>x</RECEIPT>",
            "<RECEIPT/>",
        ] {
            let events = s.receive("", with(none)).unwrap();
            assert_eq!(events.len(), 1, "{none}");
        }
        // Our own documents never ask for a receipt.
        let ours = s
            .receive("", message(5, json!({"txt":{"t":"normal","v":"x"}})))
            .unwrap();
        assert_eq!(ours.len(), 1);
    }

    #[test]
    fn signature_change_updates_the_card() {
        let mut s = live();
        s.name = "李川".into();
        s.initial = true;
        s.ready = true;
        let events = s.receive("", change_sign("新签名 <测试>")).unwrap();
        assert!(matches!(
            &events[..],
            [Payload::Profile { info, .. }] if info.signature == "新签名 <测试>"
        ));
        // Same value, invalid values and a missing element change nothing.
        for bytes in [
            change_sign("新签名 <测试>"),
            change_sign(&"长".repeat(257)),
            doc(1002, "<SIGN>a\tb</SIGN>"),
            doc(1002, ""),
        ] {
            assert!(s.receive("", bytes).unwrap().is_empty());
        }
        assert!(matches!(
            &s.receive("", change_sign("")).unwrap()[..],
            [Payload::Profile { info, .. }] if info.signature.is_empty()
        ));
        // Before the handshake completes the change waits for the card.
        let mut early = Session::default();
        assert!(early.receive("", change_sign("x")).unwrap().is_empty());
    }

    #[test]
    fn cues_tolerate_missing_and_odd_fields() {
        let mut s = live();
        // TYPE is optional, as 3.4.3055 never reads it; bad values are dropped.
        for (code, body, want) in [
            (1008, "", Some(Cue::Typing { kind: 0 })),
            (
                1008,
                "<TYPE>7</TYPE><EXTRA/>",
                Some(Cue::Typing { kind: 7 }),
            ),
            (1008, "<TYPE>-1</TYPE>", None),
            (1022, "<TYPE> 0 </TYPE>", Some(Cue::OfflineSent { kind: 0 })),
            (1023, "<TYPE>99999999999</TYPE>", None),
            (1006, "", None),
            (1006, "<MSG_ID>0</MSG_ID>", None),
            (1006, "<MSG_ID>abc</MSG_ID>", None),
            (1024, "<FILE>1</FILE><FILE_SIZE>3</FILE_SIZE>", None),
            (
                1024,
                "<FILE_SIZE>3</FILE_SIZE><FILE_NAME>C:\\a\\b.txt</FILE_NAME>",
                Some(Cue::RemindFile(RemindFile {
                    group: None,
                    flag: 0,
                    file: false,
                    size: 3,
                    name: "b.txt".into(),
                })),
            ),
            (
                1025,
                "<FILE_SIZE>3</FILE_SIZE><FILE_NAME>b</FILE_NAME>",
                None,
            ),
            (
                1024,
                "<FILE_SIZE>x</FILE_SIZE><FILE_NAME>b</FILE_NAME>",
                None,
            ),
        ] {
            let got = s.receive("", doc(code, body)).unwrap();
            assert_eq!(
                got,
                want.map(Payload::Cue).into_iter().collect::<Vec<_>>(),
                "{code} {body}"
            );
        }
        // docver is never read, and a missing one is fine.
        let raw = raw(
            1008,
            "<X_SEND_WRITTING><TYPE>0</TYPE></X_SEND_WRITTING>".into(),
        );
        assert_eq!(s.receive("", raw).unwrap().len(), 1);
        // Nothing before the handshake, and nothing without MSG support.
        let mut early = Session::default();
        assert!(early.receive("", typing()).unwrap().is_empty());
        let mut mute = Session {
            sent: true,
            ..Default::default()
        };
        assert!(mute.receive("", read_receipt(1)).unwrap().is_empty());
    }
}
