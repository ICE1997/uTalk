//! QGROUP attachments are per-recipient share tickets. No directory browsing,
//! password prompts or persistent share service are exposed here.
use super::*;
use crate::FileMeta;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Attachment {
    pub id: String,
    pub name: String,
    pub size: u64,
    pub folder: bool,
}

impl Attachment {
    pub fn meta(&self) -> FileMeta {
        FileMeta {
            id: 1,
            name: self.name.clone(),
            size: self.size,
            modified: 0,
            image: false,
        }
    }
    pub fn part(&self) -> Value {
        // Classic extracts the basename from a Windows path. Never disclose the source path.
        let kind = if self.folder {
            "offline_folder"
        } else {
            "offline_file"
        };
        let size = if self.folder { 0 } else { self.size };
        json!([{"txt":{"t":"compatible","v":"请使用支持群附件的客户端接收文件"}},
            {"file2":{"a":"false","i":self.id,"s":size.to_string(),"t":kind,"v":format!("C:\\{}",self.name)}}])
    }
}
pub(super) fn attachment(item: &Value) -> Option<Attachment> {
    let f = &item["file2"];
    if item.as_object()?.len() != 1 || f["a"] != "false" {
        return None;
    }
    let folder = match f["t"].as_str()? {
        "offline_file" => false,
        "offline_folder" => true,
        _ => return None,
    };
    let size = match f["s"].as_str()? {
        "0" if folder => 0,
        s => number(s)?,
    };
    let v = Attachment {
        id: wire::device_id(f["i"].as_str()?.as_bytes())?,
        name: f["v"].as_str()?.rsplit(['\\', '/']).next()?.into(),
        size,
        folder,
    };
    v.meta().validate().ok()?;
    Some(v)
}

#[derive(Debug, Clone, PartialEq)]
pub enum Control {
    Request {
        request: u64,
        id: String,
        resume: bool,
        channel: Option<String>,
    },
    File {
        request: u64,
        fid: u64,
        size: u64,
        modified: u64,
    },
    Folder {
        request: u64,
        channel: String,
    },
    Failure {
        request: u64,
        folder: bool,
    },
}

pub(super) fn parse(code: u32, root: Node) -> Option<Control> {
    // Conflicting control fields cannot safely identify a share or retry.
    for key in [
        "REQ_ID",
        "SHARE_ID",
        "CHANNEL_ID",
        "CHECK_PWD",
        "GO_ON",
        "ERR",
        "FILE_ID",
        "FILE_SIZE",
        "LAST_MODIFY",
    ] {
        if root
            .children()
            .filter(|n| n.has_tag_name(key))
            .nth(1)
            .is_some()
        {
            return None;
        }
    }
    let request = number(field(root, "REQ_ID")?)?;
    let channel = || wire::device_id(field(root, "CHANNEL_ID")?.as_bytes());
    Some(match code {
        5004 | 5006 => {
            for key in ["SHARE_PATH", "SHARE_PWD"] {
                let mut nodes = root.children().filter(|n| n.has_tag_name(key));
                if nodes.next()?.has_children() || nodes.next().is_some() {
                    return None;
                }
            }
            let resume = match field(root, "GO_ON")? {
                "0" => false,
                "1" => true,
                _ => return None,
            };
            if field(root, "CHECK_PWD")? != "0" {
                return None;
            }
            Control::Request {
                request,
                resume,
                id: wire::device_id(field(root, "SHARE_ID")?.as_bytes())?,
                channel: if code == 5006 { Some(channel()?) } else { None },
            }
        }
        5005 | 5007 if field(root, "ERR")?.parse::<i32>().ok()? != 0 => Control::Failure {
            request,
            folder: code == 5007,
        },
        5005 => Control::File {
            request,
            fid: number(field(root, "FILE_ID")?)?,
            size: number(field(root, "FILE_SIZE")?)?,
            modified: field(root, "LAST_MODIFY")?.parse().ok()?,
        },
        5007 => Control::Folder {
            request,
            channel: channel()?,
        },
        _ => return None,
    })
}

pub fn request(req: u64, id: &str, channel: Option<&str>) -> Vec<u8> {
    let extra = channel
        .map(|c| format!("<CHANNEL_ID>{c}</CHANNEL_ID>"))
        .unwrap_or_default();
    encode(
        if channel.is_some() { 5006 } else { 5004 },
        format!(
            "<REQ_ID>{req}</REQ_ID><SHARE_ID>{id}</SHARE_ID><SHARE_PATH></SHARE_PATH><SHARE_PWD></SHARE_PWD>{extra}<CHECK_PWD>0</CHECK_PWD><GO_ON>0</GO_ON>"
        ),
    )
}

pub fn file_reply(req: u64, fid: u64, meta: &FileMeta) -> Vec<u8> {
    encode(
        5005,
        format!(
            "<ERR>0</ERR><REQ_ID>{req}</REQ_ID><FILE_ID>{fid}</FILE_ID><FILE_SIZE>{}</FILE_SIZE><LAST_MODIFY>{}</LAST_MODIFY>",
            meta.size, meta.modified
        ),
    )
}
pub fn folder_reply(req: u64, channel: &str) -> Vec<u8> {
    encode(
        5007,
        format!("<ERR>0</ERR><REQ_ID>{req}</REQ_ID><CHANNEL_ID>{channel}</CHANNEL_ID>"),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    const ID: &str = "0123456789abcdef0123456789abcdef";

    #[test]
    fn classic_group_share_is_one_card_and_a_direct_one_is_an_offline_file() {
        let mut session = Session {
            sent: true,
            chat: true,
            ..Default::default()
        };
        session.info.groups = true;
        let part = json!([
            {"txt":{"t":"compatible","v":"请升级"}},
            {"file2":{"a":"false","i":ID,"s":"44","t":"offline_file","v":"C:\\私有目录\\资料 & 记录.txt"}}
        ]);
        let packet = |part| group::message(ID, 3, part);
        let mut read = |p| session.receive(ID, p).unwrap();
        let card = Attachment {
            id: ID.into(),
            name: "资料 & 记录.txt".into(),
            size: 44,
            folder: false,
        };
        for p in [part.clone(), card.part()] {
            assert!(
                matches!(read(packet(p)).as_slice(),[Payload::Group(frame)] if matches!(&frame.body,group::Body::Message(3,_,parts) if parts==&[Part::Share(card.clone())]))
            );
        }
        assert!(!card.part().to_string().contains("私有目录"));
        // The same card in a direct chat is a 离线文件, never a direct offer.
        assert!(
            matches!(read(message(4, part.clone())).as_slice(), [Payload::Message { parts, .. }] if parts == &[Part::Share(card.clone())])
        );
        for (key, bad) in [
            ("i", "1234"),
            ("i", "00000000000000000000000000000000"),
            ("v", "C:\\private\\CON.bin"),
            ("v", ".."),
            ("s", "0"),
            ("s", "9007199254740992"),
            ("a", "true"),
            ("t", "share_directory"),
        ] {
            let mut invalid = part.clone();
            invalid[1]["file2"][key] = json!(bad);
            assert!(read(packet(invalid)).is_empty(), "{key} {bad}");
        }
        let mut mixed = part.clone();
        mixed[0]["txt"]["t"] = json!("normal");
        mixed
            .as_array_mut()
            .unwrap()
            .push(json!({"img":{"t":"feihu","v":format!("29|{ID}")}}));
        mixed
            .as_array_mut()
            .unwrap()
            .push(json!({"txt":{"t":"normal","v":"结尾"}}));
        assert!(
            matches!(read(packet(mixed)).as_slice(),[Payload::Group(frame)] if matches!(&frame.body,group::Body::Message(_,_,p) if matches!(p.as_slice(),[Part::Text(a),Part::Share(_),Part::Image(_),Part::Text(b)] if a=="请升级" && b=="结尾")))
        );
        assert!(read(packet(json!([part[1], part[1]]))).is_empty());
    }

    #[test]
    fn classic_share_controls_require_group_session_and_root_ticket() {
        let mut session = Session {
            sent: true,
            chat: true,
            ..Default::default()
        };
        let req = |path: &str, pwd: &str| {
            encode(
                5004,
                format!(
                    "<REQ_ID>2</REQ_ID><SHARE_ID>{ID}</SHARE_ID><SHARE_PATH>{path}</SHARE_PATH><SHARE_PWD>{pwd}</SHARE_PWD><CHECK_PWD>0</CHECK_PWD><GO_ON>0</GO_ON>"
                ),
            )
        };
        assert!(session.receive(ID, req("", "")).unwrap().is_empty());
        session.info.groups = true;
        session.info.folder_port = Some(9014);
        assert!(session.supports(&request(1, ID, Some(ID)), true));
        assert!(!session.supports(&request(1, ID, None), true));
        let mut read = |p| session.receive(ID, p).unwrap();
        assert_eq!(
            read(req("", "")),
            [Payload::Share(Control::Request {
                request: 2,
                resume: false,
                id: ID.into(),
                channel: None
            })]
        );
        // GO_ON is a hint. The offset in the subsequent TCP request wins.
        let retry = |flag: &str| {
            encode(
                5004,
                format!(
                    "<REQ_ID>3</REQ_ID><SHARE_ID>{ID}</SHARE_ID><SHARE_PATH/><SHARE_PWD/><CHECK_PWD>0</CHECK_PWD><GO_ON>{flag}</GO_ON>"
                ),
            )
        };
        assert_eq!(
            read(retry("1")),
            [Payload::Share(Control::Request {
                request: 3,
                resume: true,
                id: ID.into(),
                channel: None
            })]
        );
        for p in [
            retry("2"),
            retry("0</GO_ON><GO_ON>1"),
            retry("1</GO_ON><REQ_ID>4</REQ_ID><GO_ON>0"),
            req("sub", ""),
            req("<name/>", ""),
            req("", "pw"),
            request(0, ID, None),
            request(1, ID, Some("bad")),
        ] {
            assert!(read(p).is_empty());
        }
        let reply=encode(5005,"<ERR>0</ERR><REQ_ID>913</REQ_ID><FILE_ID>18638</FILE_ID><FILE_SIZE>44</FILE_SIZE><LAST_MODIFY>1798284386</LAST_MODIFY>".into());
        assert_eq!(
            read(reply),
            [Payload::Share(Control::File {
                request: 913,
                fid: 18638,
                size: 44,
                modified: 1798284386
            })]
        );
        assert_eq!(
            read(encode(5007, "<ERR>1</ERR><REQ_ID>914</REQ_ID>".into())),
            [Payload::Share(Control::Failure {
                request: 914,
                folder: true
            })]
        );
    }
}
