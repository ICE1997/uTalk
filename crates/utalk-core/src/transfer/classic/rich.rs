//! Prepare and submit a single direct document containing text and images.
use super::{Destination, packet_id};
use crate::{
    Addr, Direct, Engine, Error, Event, Handle, Quote, Result, classic::streams as tcp,
    classic::text, nwt_codec as codec, rooms, transfer::Source,
};

pub(crate) enum Prepared {
    Text(String, Option<Quote>),
    Image(Box<Source>, [u8; 16]),
}

impl Handle {
    /// Hash files before entering the engine. No invitations or text leave the
    /// machine until every image fits in one validated Classic 1004 document.
    pub async fn native_rich(
        &self,
        addr: Addr,
        device: String,
        parts: Vec<rooms::Inline>,
        quote: Option<Quote>,
    ) -> Result<()> {
        self.rich(addr, device, parts, quote, None).await
    }

    /// A document that waited for its recipient since `queued` (Unix
    /// seconds): the 内网通 contact shows it at that time.
    pub async fn queued_native_rich(
        &self,
        addr: Addr,
        device: String,
        parts: Vec<rooms::Inline>,
        quote: Option<Quote>,
        queued: u64,
    ) -> Result<()> {
        self.rich(addr, device, parts, quote, Some(queued)).await
    }

    async fn rich(
        &self,
        addr: Addr,
        device: String,
        parts: Vec<rooms::Inline>,
        mut quote: Option<Quote>,
        queued: Option<u64>,
    ) -> Result<()> {
        let images = parts
            .iter()
            .filter(|p| matches!(p, rooms::Inline::Image(_)))
            .count();
        if !(1..=16).contains(&images) || parts.len() > 33 {
            return Err(Error::Capacity);
        }
        let mut prepared = Vec::with_capacity(parts.len());
        let mut total = 0;
        for part in parts {
            prepared.push(match part {
                rooms::Inline::Image(path) => {
                    let mut source = Source::open(path, true).await?;
                    let digest = tcp::image_digest(&mut source.file, source.meta.size).await?;
                    Prepared::Image(Box::new(source), digest)
                }
                rooms::Inline::Text { text, mentions } => {
                    let reply = quote.take();
                    let body = reply.as_ref().map(|q| q.plain(&text));
                    let content = body.as_deref().unwrap_or(&text);
                    total += content.chars().count();
                    if !mentions.is_empty()
                        || text.trim().is_empty()
                        || !text::valid_text(content)
                        || total > text::MAX_TEXT
                    {
                        return Err(Error::Room(
                            "原生图文最多 4096 字（含引用），请检查文字内容",
                        ));
                    }
                    Prepared::Text(text, reply)
                }
            });
        }
        if quote.is_some() {
            return Err(Error::Room("请填写引用回复文字"));
        }
        self.expecting(None)
            .direct(
                addr,
                Direct::NativeRich {
                    device,
                    parts: prepared,
                    queued,
                },
            )
            .await
    }
}
impl Engine {
    pub(crate) fn send_rich(
        &mut self,
        addr: Addr,
        device: String,
        parts: Vec<Prepared>,
        queued: Option<u64>,
    ) -> Result<()> {
        let images = parts
            .iter()
            .filter(|p| matches!(p, Prepared::Image(..)))
            .count();
        let has_text = images != parts.len();
        if !self.pool.has_capacity(images) || (has_text && self.messaging.receipts.full()) {
            return Err(Error::Capacity);
        }
        let id = packet_id();
        let doc = rooms::new_id();
        let mut dt = Vec::with_capacity(parts.len());
        let mut items = Vec::with_capacity(images);
        // All image tasks share the receipt number. TCP uses independent FIDs.
        let mut events = Vec::with_capacity(parts.len());
        let result = (|| {
            for p in parts {
                let document = Some(doc.clone());
                match p {
                    Prepared::Text(text, reply) => {
                        let body = reply.as_ref().map(|q| q.plain(&text));
                        if let serde_json::Value::Array(text) =
                            codec::text_parts(body.as_ref().unwrap_or(&text))
                        {
                            dt.extend(text);
                        }
                        events.push(if let Some(quote) = reply {
                            Event::Reply {
                                addr,
                                id,
                                text,
                                quote,
                                outgoing: true,
                                document,
                            }
                        } else {
                            Event::Outgoing {
                                batch_item: None,
                                addr,
                                id,
                                text,
                                document,
                            }
                        });
                    }
                    Prepared::Image(src, digest) => {
                        let mut item = self.queue_native(
                            addr,
                            device.clone(),
                            *src,
                            Destination::DirectImage {
                                receipt_id: id,
                                digest,
                                parts: &mut dt,
                            },
                        )?;
                        self.bind_classic_document(&mut item, &doc);
                        items.push(item.clone());
                        events.push(Event::Transfer { item });
                    }
                }
            }
            let frame = codec::direct_document(id, serde_json::Value::Array(dt), &doc, queued);
            self.native_route(addr, &device)?
                .0
                .file(*addr.ip(), &device, Some(id), frame)
        })();
        if let Err(e) = result {
            self.discard_unsent(items);
            return Err(e);
        }
        if has_text {
            self.messaging.receipts.native(addr, id);
        }
        for event in events {
            (self.emit)(event)
        }
        Ok(())
    }
}
