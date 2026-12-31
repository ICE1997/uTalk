//! uTalk 群由群主维护带版本的成员表，按成员逐个发送。安装标识只用于路由，
//! 设备可信性由连接层校验。以 nwt: 开头的群走 classic 原生协议。
mod classic;
mod edits;
mod incoming;
mod publish;
use publish::Shared;
mod roster;
mod submission;
mod text;

use crate::{
    Addr, Body, Charset, Config, Engine, Error, Event, Folder, Handle, Peer, Result, Services,
    launch, transfer::GroupFile,
};
use serde::Deserialize;
use std::path::PathBuf;
use utalk_domain::rooms::label;
pub use utalk_domain::rooms::{
    Book, Delivery, Details, Member, Post, Room, Snippet, State, TextIdentity, TextPlan,
    TextResult, TextRetry, TransferSummary, Update,
};
pub use utalk_domain::{Classic, Seat};
use utalk_protocol::{
    utalk::{Envelope, Wire},
    valid_id,
};
use uuid::Uuid;

pub fn new_id() -> String {
    Uuid::new_v4().simple().to_string()
}
const INVALID_ROOM: Error = Error::Room("群信息已变更、权限不足或会话无效");
fn check(ok: bool) -> Result<()> {
    if ok { Ok(()) } else { Err(INVALID_ROOM) }
}

impl From<utalk_domain::InvalidRecipients> for Error {
    fn from(_: utalk_domain::InvalidRecipients) -> Self {
        INVALID_ROOM
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "action", rename_all = "camelCase")]
pub enum Edit {
    Save {
        id: String,
        version: u32,
        name: String,
        members: Vec<String>,
        announcement: String,
    },
    Join {
        id: String,
    },
    Leave {
        id: String,
    },
}

#[derive(Clone)]
pub enum Attachment<F = PathBuf> {
    File(F),
    /// 经典版按成员发送可续传的 1009 邀请，投递结果仍归此群。
    /// 同一条消息不能附带正文、引用或其他附件。
    MemberFile(F),
    Image(F),
    Folder(Folder),
}

pub enum Inline<F = PathBuf> {
    Text { text: String, mentions: Vec<String> },
    Image(F),
}

pub(super) enum TextAttempt {
    First { automatic: bool },
    Retry(Box<TextRetry>),
}

pub(super) enum Command {
    Text(Post, TextAttempt),
    Rich(Post, Vec<Inline<GroupFile>>, Option<Vec<String>>),
    Edit(Edit),
    Send(Post, Option<GroupFile>, Option<Vec<String>>),
    Bundle(Post, Vec<Attachment<GroupFile>>),
    /// One folder: a card in a native group, an offer to each uTalk member
    /// that takes one.
    Folder(Post, Box<Folder>),
    ClassicDirect {
        addr: Addr,
        uid: String,
        target: String,
    },
    Recall {
        room: Option<String>,
        target: String,
        peers: Vec<String>,
    },
}

pub async fn start(
    cfg: Config,
    book: Book,
    emit: impl Fn(Event) + Send + Sync + 'static,
) -> Result<Handle> {
    check(valid_id(&book.me))?;
    launch(cfg, None, Some(book), Services::Standard, emit).await
}

impl Engine {
    pub(super) async fn room_command(&mut self, command: Command) -> Result<()> {
        check(valid_id(&self.groups.book.me))?;
        if command.classic() {
            return self.classic_command(command).await;
        }
        if self.socket.is_none() {
            return Err(Error::Room("仅内网通原生模式不支持 uTalk 群聊"));
        }
        match command {
            Command::Edit(edit) => self.edit_utalk_room(edit).await,
            Command::Text(post, attempt) => self.room_text(post, attempt).await,
            Command::Send(post, file, recipients) => {
                self.publish(post, file.map(Shared::File), recipients.as_deref())
                    .await
            }
            Command::Folder(post, tree) => {
                self.publish(post, Some(Shared::Folder(tree)), None).await
            }
            Command::Recall {
                room,
                target,
                peers,
            } => self.send_recall(room, target, peers).await,
            Command::ClassicDirect { .. } => Err(Error::Inactive),
            Command::Rich(..) => Err(Error::Room("图文消息仅支持内网通原生群")),
            Command::Bundle(..) => Err(Error::Room("多个附件仅支持内网通原生群")),
        }
    }

    fn room_event(&self, event: Update) {
        (self.emit)(Event::Space(Box::new(event)))
    }

    fn seat(&self, id: &str) -> Result<Seat> {
        check(valid_id(id))?;
        self.groups
            .book
            .seats
            .get(id)
            .cloned()
            .ok_or(Error::Room("找不到群聊，请重新连接"))
    }

    fn endpoint(&self, node: &str) -> Result<Peer> {
        let mut endpoints = self
            .peers
            .values()
            .filter(|(peer, _)| peer.node.as_deref() == Some(node));
        let peer = endpoints.next().ok_or(Error::Offline)?.0.clone();
        check(
            endpoints.next().is_none()
                && !peer.changed
                && peer.charset == Charset::Utf8
                && node != self.groups.book.me,
        )?;
        Ok(peer)
    }

    fn payload(&self, to: &str, body: Wire) -> Result<String> {
        Ok(Envelope {
            from: self.groups.book.me.clone(),
            to: to.into(),
            body,
        }
        .encode()?)
    }

    async fn control(&mut self, to: &str, body: Wire) -> Result<u64> {
        let peer = self.endpoint(to)?;
        let data = self.payload(to, body)?;
        self.send_packet(peer.addr, &Body::Space { data, file: None }, Charset::Utf8)
            .await
    }
}
