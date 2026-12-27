//! Classic QGROUP. Only the identifier on the wire is shared with other clients.
use super::*;
use crate::rooms::{Member, Seat};
use std::collections::HashSet;

pub(super) const TAGS: [&str; 12] = [
    "X_QGROUP_INVITE",
    "X_QGROUP_INVITE_RSP",
    "X_QGROUP_PUSH_INFO",
    "X_QGROUP_PUSH_USER",
    "X_QGROUP_REQ_INFO",
    "X_QGROUP_REQ_INFO_RSP",
    "X_QGROUP_REQ_USER",
    "X_QGROUP_REQ_USER_RSP",
    "X_QGROUP_DISMISS",
    "X_QGROUP_EXIT",
    "X_QGROUP_KICK",
    "X_QGROUP_SEND_MSG",
];

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Info {
    pub owner: String,
    pub name: String,
    pub announcement: String,
    pub info_version: u32,
    pub user_version: u32,
    pub users: Option<Vec<Member>>,
}
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Body {
    Update(Info),
    Response(bool),
    Request,
    Removed,
    Dismiss,
    Exit,
    Message(u64, Option<String>, Vec<Part>),
    Retrieve(String),
}
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Frame {
    pub id: String,
    pub code: u32,
    pub body: Body,
}

fn uid(s: &str) -> Option<String> {
    wire::device_id(s.as_bytes())
}

fn metadata(node: Node, users: Option<Node>) -> Option<Info> {
    let owner = uid(field(node, "QGROUP_MASTER")?)?;
    let name = field(node, "QGROUP_NAME")?.trim();
    let announcement = field(node, "QGROUP_ANN").unwrap_or("");
    if name.is_empty()
        || name.chars().count() > 128
        || name.chars().any(char::is_control)
        || announcement.chars().count() > 4096
    {
        return None;
    }
    let users = if let Some(list) = users {
        let mut seen = HashSet::new();
        let mut members = Vec::new();
        for item in list.children().filter(Node::is_element) {
            if !item.has_tag_name("ID") || members.len() >= 256 {
                return None;
            }
            let id = uid(item.text()?)?;
            if !seen.insert(id.clone()) {
                return None;
            }
            let nick = item
                .attribute("name")
                .map(str::trim)
                .filter(|n| !n.is_empty())
                .unwrap_or(&id);
            if nick.chars().count() > 128 || nick.chars().any(char::is_control) {
                return None;
            }
            members.push(Member {
                nick: nick.into(),
                id,
                joined: true,
            });
        }
        if !seen.contains(&owner) {
            return None;
        }
        Some(members)
    } else {
        None
    };
    Some(Info {
        owner,
        name: name.into(),
        announcement: announcement.into(),
        info_version: field(node, "QGROUP_INFO_VER").unwrap_or("0").parse().ok()?,
        user_version: field(node, "QGROUP_USER_VER").unwrap_or("0").parse().ok()?,
        users,
    })
}
pub(super) fn parse(code: u32, root: Node) -> Option<Frame> {
    let info = child(root, "INFO");
    let gid = uid(field(info.unwrap_or(root), "QGROUP_ID")?)?;
    if let Some(outer) = field(root, "QGROUP_ID")
        && uid(outer)? != gid
    {
        return None;
    }
    let body = match code {
        3001 => Body::Response(match field(root, "ACTION")? {
            "1" => true,
            "2" => false,
            _ => return None,
        }),
        3004 | 3006 => Body::Request,
        3008 => Body::Dismiss,
        3009 => Body::Exit,
        3010 => Body::Removed,
        3007 if matches!(field(root, "RET"), Some("10" | "12")) => Body::Removed,
        3005 | 3007 if field(root, "RET") != Some("20") => return None,
        3000 | 3002 | 3003 | 3005 | 3007 => Body::Update(metadata(
            info?,
            if matches!(code, 3003 | 3007) {
                Some(child(root, "USER")?)
            } else {
                None
            },
        )?),
        3011 => {
            let mid = number(field(root, "MSG_ID")?)?;
            match content(root, mid, true)? {
                Payload::Message {
                    document, parts, ..
                } => Body::Message(mid, document, parts),
                Payload::Retrieve { target, .. } => Body::Retrieve(target),
                _ => return None,
            }
        }
        _ => return None,
    };
    Some(Frame {
        id: format!("nwt:{gid}"),
        code,
        body,
    })
}
fn identifier(id: &str) -> String {
    format!("<QGROUP_ID>{}</QGROUP_ID>", id.trim_start_matches("nwt:"))
}
pub(crate) fn signal(code: u32, id: &str) -> Vec<u8> {
    encode(code, identifier(id))
}
pub(crate) fn response(id: &str, nick: &str, accept: bool) -> Vec<u8> {
    encode(
        3001,
        format!(
            "{}<USER_NAME>{}</USER_NAME><ACTION>{}</ACTION>",
            identifier(id),
            escape(nick),
            if accept { 1 } else { 2 }
        ),
    )
}
pub(crate) fn removed(id: &str, code: u32) -> Vec<u8> {
    encode(code, format!("<RET>10</RET>{}", identifier(id)))
}
pub(crate) fn roster(code: u32, seat: &Seat) -> Vec<u8> {
    let room = &seat.room;
    let versions = seat.native.as_ref().expect("native room");
    let id = identifier(&room.id);
    let mut body = String::new();
    if matches!(code, 3005 | 3007) {
        body = format!("<RET>20</RET>{id}")
    }
    body.push_str(&format!(
        "<INFO>{id}<QGROUP_NAME>{}</QGROUP_NAME><QGROUP_MASTER>{}</QGROUP_MASTER>\
    <QGROUP_INTR></QGROUP_INTR><QGROUP_ANN>{}</QGROUP_ANN>\
    <QGROUP_INFO_VER>{}</GROUP_INFO_VER><QGROUP_USER_VER>{}</QGROUP_USER_VER>\
    <QGROUP_ALLOW_OTHER_ADD>0</QGROUP_ALLOW_OTHER_ADD><QGROUP_PHOTO_MD5></QGROUP_PHOTO_MD5></INFO>",
        escape(&room.name),
        room.owner,
        escape(&room.announcement),
        versions.info_version,
        versions.user_version
    ));
    if matches!(code, 3003 | 3007) {
        body.push_str("<USER>");
        for member in room.members.iter().filter(|m| m.joined) {
            body.push_str(&format!(
                r#"<ID name="{}">{}</ID>"#,
                escape(&member.nick),
                member.id
            ));
        }
        body.push_str("</USER>");
    }
    encode(code, body)
}
pub(crate) fn message(id: &str, number: u64, part: Value) -> Vec<u8> {
    document(id, number, part, &Uuid::new_v4().simple().to_string())
}
pub(crate) fn document(id: &str, number: u64, part: Value, doc: &str) -> Vec<u8> {
    encode(
        3011,
        format!(
            "{}<MSG_ID>{number}</MSG_ID><MSG>{}</MSG><HIDE_RECORD>0</HIDE_RECORD>",
            identifier(id),
            rich_text(part, doc)
        ),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn forwarded_transcript_uses_ordinary_classic_text_in_direct_and_group() {
        let uid = "1".repeat(32);
        let id = format!("nwt:{}", "2".repeat(32));
        let mut session = Session {
            sent: true,
            chat: true,
            ..Default::default()
        };
        session.info.groups = true;
        let transcript =
            "【聊天记录 · 1/1】\n林工　2026-12-26 11:03:04\n│ 你好 & <群>\n│ [文件] a.txt";
        let part = json!({"txt":{"t":"normal","v":transcript}});
        let expected = [Part::Text(transcript.into())];
        assert!(
            matches!(session.receive(&uid,super::super::message(51,part.clone())).unwrap().as_slice(),
            [Payload::Message{parts,..}] if parts==&expected)
        );
        assert!(
            matches!(session.receive(&uid,message(&id,52,part)).unwrap().as_slice(),
            [Payload::Group(f)] if f.id==id && matches!(&f.body,Body::Message(52,Some(_),parts) if parts==&expected))
        );
    }
    #[test]
    fn classic_group_wire_is_gated_and_scoped() {
        let uid = "1".repeat(32);
        let id = format!("nwt:{}", "2".repeat(32));
        let mut session = Session::default();
        let msg = message(&id, 51, json!({"txt":{"t":"normal","v":"你好 & <群>"}}));
        assert!(session.receive(&uid, msg.clone()).unwrap().is_empty());
        session.sent = true;
        session.chat = true;
        assert!(session.receive(&uid, msg.clone()).unwrap().is_empty());
        session.info.groups = true;
        assert!(
            matches!(session.receive(&uid,msg).unwrap().pop(),Some(Payload::Group(f)) if f.id==id&&matches!(f.body,Body::Message(51,Some(_),ref parts) if parts==&[Part::Text("你好 & <群>".into())]))
        );
        let user = format!(r#"<ID name="A &amp; B">{uid}</ID>"#);
        let packet = |users: &str| {
            encode(
                3003,
                format!(
                    "<INFO>{}<QGROUP_NAME>项目</QGROUP_NAME><QGROUP_MASTER>{uid}</QGROUP_MASTER><QGROUP_INFO_VER>21</GROUP_INFO_VER></INFO><USER>{users}</USER>",
                    identifier(&id)
                ),
            )
        };
        assert!(
            matches!(session.receive(&uid,packet(&user)).unwrap().pop(),Some(Payload::Group(f)) if matches!(&f.body,Body::Update(Info{info_version:21,users:Some(m),..}) if m[0].nick=="A & B"))
        );
        for bad in [
            "".to_string(),
            user.repeat(2),
            user.replace(&uid, &"3".repeat(32)),
        ] {
            assert!(session.receive(&uid, packet(&bad)).unwrap().is_empty());
        }
    }
}
