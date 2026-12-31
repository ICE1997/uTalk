//! 在引擎任务外校验附件、准备文件句柄与图片快照，随后提交单条命令。
use super::{Attachment, Command, Edit, Inline, Post, check};
use crate::{
    Action, Addr, Folder, Handle, Result,
    transfer::{FileAccess, GroupFiles},
};
use std::path::PathBuf;

// 指定成员时，上层已校验来源。空名单仍属指定成员，后续校验必须拒绝，不能回退到全群。
fn file_access(recipients: Option<&[String]>) -> FileAccess {
    match recipients {
        Some(_) => FileAccess::Reviewed,
        None => FileAccess::Local,
    }
}

impl Handle {
    pub(super) async fn space(&self, cmd: Command) -> Result<()> {
        self.request(Action::Space(Box::new(cmd))).await
    }

    pub async fn edit_room(&self, edit: Edit) -> Result<()> {
        self.space(Command::Edit(edit)).await
    }

    pub async fn post_folder(&self, post: Post, tree: Folder) -> Result<()> {
        if post.room.starts_with("nwt:") {
            return self.post_bundle(post, vec![Attachment::Folder(tree)]).await;
        }
        tree.verify().await?;
        self.space(Command::Folder(post, Box::new(tree))).await
    }

    pub async fn post_rich(&self, post: Post, parts: Vec<Inline>) -> Result<()> {
        self.send_rich(post, parts, None).await
    }

    /// 仅按提交时的群版本，向列表中的成员发送一份经典版图文。
    pub async fn post_rich_selected(
        &self,
        post: Post,
        parts: Vec<Inline>,
        recipients: Vec<String>,
    ) -> Result<()> {
        self.send_rich(post, parts, Some(recipients)).await
    }

    async fn send_rich(
        &self,
        post: Post,
        parts: Vec<Inline>,
        recipients: Option<Vec<String>>,
    ) -> Result<()> {
        let images = parts
            .iter()
            .filter(|part| matches!(part, Inline::Image(_)))
            .count();
        check(
            post.room.starts_with("nwt:")
                && post.text.is_empty()
                && (2..=33).contains(&parts.len())
                && (1..=16).contains(&images),
        )?;
        let mut files = GroupFiles::classic(file_access(recipients.as_deref()));
        let mut prepared = Vec::with_capacity(parts.len());
        for part in parts {
            prepared.push(match part {
                Inline::Text { text, mentions } => Inline::Text { text, mentions },
                Inline::Image(path) => Inline::Image(files.prepare_image(path).await?),
            });
        }
        self.space(Command::Rich(post, prepared, recipients)).await
    }

    pub async fn post_bundle(&self, post: Post, files: Vec<Attachment>) -> Result<()> {
        check(
            post.room.starts_with("nwt:")
                && (1..=32).contains(&files.len())
                && files
                    .iter()
                    .filter(|file| matches!(file, Attachment::Image(_)))
                    .count()
                    <= 16,
        )?;
        for file in &files {
            if matches!(file, Attachment::MemberFile(_)) {
                check(
                    files.len() == 1
                        && post.text.is_empty()
                        && post.reply.is_none()
                        && post.mentions.is_empty(),
                )?;
            }
            if let Attachment::Folder(tree) = file {
                tree.verify().await?;
            }
        }
        let mut sources = GroupFiles::classic(FileAccess::Local);
        let mut prepared = Vec::with_capacity(files.len());
        for file in files {
            prepared.push(match file {
                Attachment::Image(path) => Attachment::Image(sources.prepare_image(path).await?),
                Attachment::File(path) => Attachment::File(sources.prepare_file(path).await?),
                Attachment::MemberFile(path) => {
                    Attachment::MemberFile(sources.prepare_file(path).await?)
                }
                Attachment::Folder(tree) => Attachment::Folder(tree),
            });
        }
        self.space(Command::Bundle(post, prepared)).await
    }

    pub async fn post(&self, post: Post, file: Option<(PathBuf, bool)>) -> Result<()> {
        self.send_post(post, file, None).await
    }

    /// 重试时沿用群版本和指定成员，重新生成 post.id。
    /// 经典版的普通文件通过持久化群任务发送，不能走图片或文字通道。
    pub async fn post_selected(
        &self,
        post: Post,
        file: Option<(PathBuf, bool)>,
        recipients: Vec<String>,
    ) -> Result<()> {
        check(!post.room.starts_with("nwt:") || !matches!(file, Some((_, false))))?;
        self.send_post(post, file, Some(recipients)).await
    }

    async fn send_post(
        &self,
        post: Post,
        file: Option<(PathBuf, bool)>,
        recipients: Option<Vec<String>>,
    ) -> Result<()> {
        let Some((path, image)) = file else {
            return self.space(Command::Send(post, None, recipients)).await;
        };
        let access = file_access(recipients.as_deref());
        let mut files = if post.room.starts_with("nwt:") {
            GroupFiles::classic(access)
        } else {
            GroupFiles::utalk(access)
        };
        let source = if image {
            files.prepare_image(path).await?
        } else {
            files.prepare_file(path).await?
        };
        self.space(Command::Send(post, Some(source), recipients))
            .await
    }

    pub async fn recall_native(&self, addr: Addr, uid: String, target: String) -> Result<()> {
        self.space(Command::ClassicDirect { addr, uid, target })
            .await
    }

    pub async fn recall(
        &self,
        room: Option<String>,
        target: String,
        peers: Vec<String>,
    ) -> Result<()> {
        self.space(Command::Recall {
            room,
            target,
            peers,
        })
        .await
    }
}
