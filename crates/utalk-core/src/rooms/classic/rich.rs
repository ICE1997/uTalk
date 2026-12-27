//! Classic renders a txt/img sequence only after resolving its image references.
//! Sending each element in its own 3011 can cause later text to precede the image.
//! Keep file2 shares separate. Windows hides the other parts of a file2 document.
use super::*;

struct Row {
    post: Post,
    path: Option<PathBuf>,
    file: Option<Box<Transfer>>,
    deliveries: Vec<Delivery>,
}
impl Engine {
    pub(super) async fn publish_rich(
        &mut self,
        mut post: Post,
        parts: Vec<Inline>,
        recipients: Option<&[String]>,
    ) -> Result<()> {
        let seat = self.classic_seat(&post.room)?;
        check(current(&seat) && valid_id(&post.id))?;
        let mut author = seat.room.member(&seat.me).ok_or(Error::Inactive)?.clone();
        author.nick = self.cfg.nick.clone();
        let mut rows = Vec::with_capacity(parts.len());
        let mut total = 0;
        let mut images = 0;
        let mut reply = post.reply.take();
        for part in parts {
            let mut p = post.clone();
            p.id = new_id();
            let path = match part {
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
                        path.file_name()
                            .and_then(|n| n.to_str())
                            .ok_or(Error::File)?
                    );
                    images += 1;
                    Some(path)
                }
            };
            check(p.valid(&seat.room))?;
            rows.push(Row {
                post: p,
                path,
                file: None,
                deliveries: vec![],
            });
        }
        check(total <= 4096 && reply.is_none())?;
        let packet = classic_packet();
        let mut sent = false;
        for member in seat.recipients(recipients)? {
            let addr = self.group_peer(&member.id).map(|p| p.addr);
            let mut items = Vec::with_capacity(images);
            let attempt = async {
                let addr = addr.ok_or(Error::Offline)?;
                if !self.pool.has_capacity(images) {
                    return Err(Error::Capacity);
                }
                let mut dt = Vec::with_capacity(rows.len());
                for r in &rows {
                    if let Some(path) = &r.path {
                        let mut item = self
                            .group_image(
                                addr,
                                member.id.clone(),
                                path.clone(),
                                &mut dt,
                                recipients.is_some(),
                            )
                            .await?;
                        self.bind_classic_document(&mut item, &post.id);
                        items.push(item);
                    } else {
                        let p = &r.post;
                        let text = match &p.reply {
                            Some(q) => format!("「{}：{}」\n{}", q.name, q.excerpt, p.text),
                            None => p.text.clone(),
                        };
                        dt.push(serde_json::json!({"txt":{"t":"normal","v":text}}));
                    }
                }
                let frame =
                    group::document(&post.room, packet, serde_json::Value::Array(dt), &post.id);
                self.native
                    .as_ref()
                    .and_then(|n| n.service(*addr.ip(), &member.id))
                    .ok_or(Error::Offline)?
                    .group(*addr.ip(), &member.id, vec![(None, frame)])
            }
            .await;
            if attempt.is_err() {
                self.discard_unsent(items);
                for row in &mut rows {
                    row.deliveries.push(Delivery {
                        member: member.clone(),
                        status: if addr.is_some() { "failed" } else { "offline" }.into(),
                        uid: None,
                        individual: false,
                        summary: None,
                        route: None,
                    });
                }
                continue;
            }
            sent = true;
            let mut items = items.into_iter();
            for row in &mut rows {
                let mut delivery = Delivery {
                    member: member.clone(),
                    status: "sent".into(),
                    uid: None,
                    individual: false,
                    summary: None,
                    route: None,
                };
                if row.path.is_some() {
                    let item = items.next().expect("one task per image");
                    self.room_files
                        .insert(item.uid.clone(), (post.room.clone(), member.id.clone()));
                    delivery.uid = Some(item.uid.clone());
                    delivery.status = "pending".into();
                    row.file.get_or_insert_with(|| Box::new(item));
                }
                row.deliveries.push(delivery);
            }
        }
        if !sent {
            return Err(Error::Room("群图文未提交，请检查在线成员、图片和队列"));
        }
        for row in rows {
            let p = row.post;
            self.room_event(Update::Message {
                seat: seat.clone(),
                packet,
                text: p.text,
                file: row.file,
                details: Box::new(Details {
                    document: Some(post.id.clone()),
                    id: p.id,
                    author: author.clone(),
                    mentions: p.mentions,
                    reply: p.reply,
                    deliveries: row.deliveries,
                }),
            });
        }
        Ok(())
    }
}
