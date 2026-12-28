//! Classic shows text and images in one document, but a file card hides
//! other parts. Validate once, then queue the correct frame sequence per member.
use super::{classic_packet, current};
use crate::classic::text::valid_text;
use crate::nwt_codec::group;
use crate::rooms::{
    Attachment, Delivery, Details, Inline, Member, Post, Room, Update, check, new_id,
};
use crate::{Addr, Engine, Error, Result, Transfer, transfer::GroupFile};
use serde_json::Value;
use utalk_protocol::valid_id;

pub(super) enum Content {
    Cards(Vec<Attachment<GroupFile>>),
    Rich(Vec<Inline<GroupFile>>),
}

struct Row {
    post: Post,
    attachment: Option<Attachment<GroupFile>>,
    file: Option<Box<Transfer>>,
    deliveries: Vec<Delivery>,
}

impl Row {
    fn new(post: Post, attachment: Option<Attachment<GroupFile>>) -> Self {
        Self {
            post,
            attachment,
            file: None,
            deliveries: Vec::new(),
        }
    }
}

fn quoted_text(post: &Post) -> String {
    match &post.reply {
        Some(q) => format!("「{}：{}」\n{}", q.name, q.excerpt, post.text),
        None => post.text.clone(),
    }
}

struct Publication {
    packet: u64,
    // Rich rows share one document. Each standalone card uses its own post ID.
    document: Option<String>,
    rows: Vec<Row>,
}

impl Publication {
    fn cards(post: Post, files: Vec<Attachment<GroupFile>>, room: &Room) -> Result<Self> {
        let mut rows = Vec::with_capacity(files.len() + 1);
        if !post.text.trim().is_empty() || files.is_empty() {
            check(post.valid(room))?;
            if !valid_text(&quoted_text(&post)) {
                return Err(Error::Room("原生群文字须为 1 至 4096 字，包含引用"));
            }
            rows.push(Row::new(post.clone(), None));
        }
        for f in files {
            let (kind, path) = match &f {
                Attachment::File(path) => ("文件", path.path()),
                Attachment::MemberFile(path) => ("逐人发送", path.path()),
                Attachment::Image(path) => ("图片", path.path()),
                Attachment::Folder(tree) => ("文件夹", tree.root.as_path()),
            };
            let mut p = post.clone();
            p.text = format!(
                "[{kind}] {}",
                path.file_name()
                    .and_then(|v| v.to_str())
                    .ok_or(Error::File)?
            );
            if !rows.is_empty() {
                p.id = new_id();
                p.mentions.clear();
                p.reply = None;
            }
            check(p.valid(room))?;
            rows.push(Row::new(p, Some(f)));
        }
        Ok(Self {
            packet: classic_packet(),
            document: None,
            rows,
        })
    }

    fn rich(mut post: Post, parts: Vec<Inline<GroupFile>>, room: &Room) -> Result<Self> {
        check(valid_id(&post.id))?;
        let mut rows = Vec::with_capacity(parts.len());
        let mut total = 0;
        let mut reply = post.reply.take();
        for part in parts {
            let mut p = post.clone();
            p.id = new_id();
            let attachment = match part {
                Inline::Text { text, mentions } => {
                    p.text = text;
                    p.mentions = mentions;
                    p.reply = reply.take();
                    if !valid_text(&p.text) {
                        return Err(Error::Room("请检查群消息文字"));
                    }
                    total += p.text.chars().count();
                    if let Some(q) = &p.reply {
                        total += 4 + q.name.chars().count() + q.excerpt.chars().count();
                    }
                    None
                }
                Inline::Image(path) => {
                    p.mentions.clear();
                    p.text = format!(
                        "[图片] {}",
                        path.path()
                            .file_name()
                            .and_then(|n| n.to_str())
                            .ok_or(Error::File)?
                    );
                    Some(Attachment::Image(path))
                }
            };
            check(p.valid(room))?;
            rows.push(Row::new(p, attachment));
        }
        check(total <= 4096 && reply.is_none())?;
        Ok(Self {
            packet: classic_packet(),
            document: Some(post.id),
            rows,
        })
    }

    fn direct(&self) -> bool {
        matches!(
            self.rows.as_slice(),
            [Row {
                attachment: Some(Attachment::MemberFile(_)),
                ..
            }]
        )
    }

    fn frames(
        &self,
        room: &str,
        parts: Vec<Value>,
        mut tasks: impl Iterator<Item = u64>,
    ) -> Vec<(Option<u64>, Vec<u8>)> {
        if let Some(document) = &self.document {
            return vec![(
                None,
                group::document(room, self.packet, Value::Array(parts), document),
            )];
        }
        self.rows
            .iter()
            .zip(parts)
            .map(|(row, part)| {
                let task = row
                    .attachment
                    .as_ref()
                    .map(|_| tasks.next().expect("one task per attachment"));
                (
                    task,
                    group::document(room, task.unwrap_or(self.packet), part, &row.post.id),
                )
            })
            .collect()
    }
}

impl Engine {
    pub(super) fn publish_classic(
        &mut self,
        post: Post,
        content: Content,
        recipients: Option<&[String]>,
    ) -> Result<()> {
        let seat = self.classic_seat(&post.room)?;
        check(current(&seat))?;
        let mut author = seat.room.member(&seat.me).ok_or(Error::Inactive)?.clone();
        author.nick = self.cfg.nick.clone();
        let mut publication = match content {
            Content::Cards(files) => Publication::cards(post, files, &seat.room)?,
            Content::Rich(parts) => Publication::rich(post, parts, &seat.room)?,
        };
        let mut sent = false;
        for member in seat.recipients(recipients)? {
            sent |= self.publish_to_member(&mut publication, member);
        }
        if !sent {
            return Err(Error::Room(if publication.document.is_some() {
                "群图文未提交，请检查在线成员、图片和队列"
            } else {
                "没有可接收整条消息的在线成员，请检查附件、端口和队列"
            }));
        }
        for Row {
            post,
            file,
            deliveries,
            ..
        } in publication.rows
        {
            self.room_event(Update::Message {
                seat: seat.clone(),
                packet: publication.packet,
                text: post.text,
                details: Box::new(Details {
                    document: publication.document.clone(),
                    id: post.id,
                    author: author.clone(),
                    mentions: post.mentions,
                    reply: post.reply,
                    deliveries,
                }),
                file,
            });
        }
        Ok(())
    }

    fn publish_to_member(&mut self, publication: &mut Publication, member: &Member) -> bool {
        let addr = self.group_peer(&member.id).map(|peer| peer.addr);
        let mut items = Vec::new();
        let sent = match addr {
            Some(to) => self
                .queue_publication(publication, to, &member.id, &mut items)
                .is_ok(),
            None => false,
        };
        let mut delivery = Delivery {
            member: member.clone(),
            individual: publication.direct(),
            status: "sent".into(),
            uid: None,
            summary: None,
            route: None,
        };
        if !sent {
            self.discard_unsent(items);
            delivery.status = if addr.is_some() { "failed" } else { "offline" }.into();
            for row in &mut publication.rows {
                row.deliveries.push(delivery.clone());
            }
            return false;
        }

        let mut items = items.into_iter();
        for row in &mut publication.rows {
            let mut delivery = delivery.clone();
            if row.attachment.is_some() {
                let item = items.next().expect("one task per attachment");
                self.groups
                    .files
                    .insert(item.uid.clone(), (row.post.room.clone(), member.id.clone()));
                delivery.uid = Some(item.uid.clone());
                delivery.status = "pending".into();
                row.file.get_or_insert_with(|| Box::new(item));
            }
            row.deliveries.push(delivery);
        }
        true
    }

    // Nothing reaches ENet until the entire document has been prepared.
    // Return all partial reservations to the caller for rollback on failure.
    fn queue_publication(
        &mut self,
        publication: &Publication,
        addr: Addr,
        member: &str,
        items: &mut Vec<Transfer>,
    ) -> Result<()> {
        let files = publication
            .rows
            .iter()
            .filter(|row| row.attachment.is_some())
            .count();
        if !self.pool.has_capacity(files) {
            return Err(Error::Capacity);
        }
        let mut parts = Vec::with_capacity(publication.rows.len());
        for row in &publication.rows {
            let post = &row.post;
            let mut item = match &row.attachment {
                None => {
                    if let Value::Array(text) = crate::nwt_codec::text_parts(&quoted_text(post)) {
                        parts.extend(text);
                    }
                    continue;
                }
                Some(Attachment::MemberFile(path)) if publication.direct() => {
                    // The 1009 is already a complete direct invitation. No
                    // 3011 is sent and no group recall ID is attached.
                    items.push(self.member_file(addr, member.to_owned(), path, post)?);
                    return Ok(());
                }
                Some(Attachment::MemberFile(_)) => return Err(Error::File),
                Some(Attachment::Image(path)) => {
                    self.group_image(addr, member.to_owned(), path, &mut parts)?
                }
                Some(attachment @ (Attachment::File(_) | Attachment::Folder(_))) => {
                    self.group_share(addr, member.to_owned(), attachment, post, &mut parts)?
                }
            };
            self.bind_classic_document(
                &mut item,
                publication.document.as_ref().unwrap_or(&post.id),
            );
            items.push(item);
        }
        let room = &publication.rows.first().ok_or(Error::Inactive)?.post.room;
        let frames = publication.frames(room, parts, items.iter().map(|item| item.packet));
        self.discovery
            .native
            .as_ref()
            .and_then(|n| n.service(*addr.ip(), member))
            .ok_or(Error::Offline)?
            .group(*addr.ip(), member, frames)
    }
}

#[cfg(test)]
mod tests {
    use super::{Attachment, Inline, Post, Publication, Room, group, new_id};
    use serde_json::json;

    async fn attachment(name: &str, image: bool) -> super::GroupFile {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(name);
        std::fs::write(&path, b"\x89PNG\r\n\x1a\nfixture").unwrap();
        let mut files = crate::transfer::GroupFiles::classic(crate::transfer::FileAccess::Local);
        if image {
            files.prepare_image(path).await.unwrap()
        } else {
            files.prepare_file(path).await.unwrap()
        }
    }

    fn draft() -> (Room, Post) {
        let room = Room {
            id: format!("nwt:{}", new_id()),
            owner: new_id(),
            version: 12,
            name: "测试".into(),
            members: vec![],
            announcement: String::new(),
        };
        let post = Post {
            id: new_id(),
            room: room.id.clone(),
            text: String::new(),
            version: room.version,
            reply: None,
            mentions: vec![],
        };
        (room, post)
    }

    #[tokio::test]
    async fn standalone_cards_keep_their_document_and_task_after_text() {
        let (room, mut post) = draft();
        post.text = "说明".into();
        let files = vec![
            Attachment::File(attachment("a.txt", false).await),
            Attachment::File(attachment("b.txt", false).await),
        ];
        let cards = Publication::cards(post.clone(), files, &room).unwrap();
        let [header, first, second] = cards.rows.as_slice() else {
            panic!("three rows expected")
        };
        assert_eq!(header.post.id, post.id);
        assert_ne!(first.post.id, second.post.id);
        let parts = vec![json!({"txt":1}), json!({"file2":2}), json!({"file2":3})];
        let frames = cards.frames(&room.id, parts.clone(), [41, 42].into_iter());
        assert_eq!(
            frames,
            [
                (
                    None,
                    group::document(&room.id, cards.packet, parts[0].clone(), &post.id)
                ),
                (
                    Some(41),
                    group::document(&room.id, 41, parts[1].clone(), &first.post.id)
                ),
                (
                    Some(42),
                    group::document(&room.id, 42, parts[2].clone(), &second.post.id)
                ),
            ]
        );
    }

    #[tokio::test]
    async fn rich_rows_preserve_order_and_share_a_single_recall_document() {
        let (room, post) = draft();
        let text = |s: &str| Inline::Text {
            text: s.to_owned(),
            mentions: vec![],
        };
        let parts = vec![
            text("前"),
            Inline::Image(attachment("a.png", true).await),
            text("后"),
        ];
        let rich = Publication::rich(post.clone(), parts, &room).unwrap();
        let wire = vec![json!({"txt":"前"}), json!({"img":"a"}), json!({"txt":"后"})];
        let frames = rich.frames(&room.id, wire.clone(), [41].into_iter());
        assert_eq!(
            frames,
            [(
                None,
                group::document(&room.id, rich.packet, json!(wire), &post.id)
            )]
        );
        assert_eq!(rich.document.as_deref(), Some(post.id.as_str()));
        assert!(rich.rows.iter().all(|row| row.post.id != post.id));
    }

    #[tokio::test]
    async fn direct_invitation_preserves_the_post_id_and_rejects_a_stale_roster() {
        let (room, mut post) = draft();
        let files = vec![Attachment::MemberFile(attachment("a.txt", false).await)];
        let direct = Publication::cards(post.clone(), files.clone(), &room).unwrap();
        assert!(direct.direct());
        assert_eq!(direct.rows[0].post.id, post.id);
        post.version -= 1;
        assert!(Publication::cards(post, files, &room).is_err());
    }
}
