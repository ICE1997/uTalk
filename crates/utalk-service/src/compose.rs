//! Resolve reply and forwarding sources at submission time, under the original conversation.
use crate::{
    Error, Result,
    outgoing::{Audience, Content},
    routing::DirectText,
};
use serde::Deserialize;
use utalk_core::{
    Handle, Peer,
    rooms::{Inline, Post, Snippet, new_id},
};
use utalk_domain::Quote;
use utalk_storage::{History, Message};

/// Desktop replies can reference an attachment. A delegated reply must refer
/// to readable text inside its grant and can never expose a filename.
pub enum ReplyAccess {
    Local,
    GrantedText { since: i64, through: i64 },
}

impl ReplyAccess {
    fn quote(&self, m: &Message, id: i64) -> Result<Quote> {
        if m.recalled {
            return Err(Error::Recalled);
        }
        if let Self::GrantedText { since, through } = *self
            && (m.transfer.is_some()
                || !(since..=through).contains(&m.at)
                || m.text.trim().is_empty())
        {
            return Err(Error::Unavailable);
        }
        Ok(Quote {
            packet: m.packet.parse()?,
            mine: m.status.is_some(),
            excerpt: Quote::excerpt(&m.text),
            local: Some(id),
        })
    }

    pub async fn reply(&self, db: &History, key: &str, id: Option<i64>) -> Result<Option<Quote>> {
        let Some(id) = id else { return Ok(None) };
        let m = db.get_message(key, id).await?;
        self.quote(&m, id).map(Some)
    }
}

#[derive(Clone, Deserialize)]
pub struct RoomTarget {
    pub id: String,
    pub version: u32,
}
impl RoomTarget {
    pub fn post(self) -> Post {
        Post {
            room: self.id,
            version: self.version,
            id: new_id(),
            text: String::new(),
            reply: None,
            mentions: vec![],
        }
    }

    pub async fn compose(
        self,
        db: &History,
        text: String,
        reply: Option<i64>,
        mentions: Vec<String>,
    ) -> Result<Post> {
        let mut post = self.post();
        post.text = text;
        post.mentions = mentions;
        if let Some(id) = reply {
            let m = db.get_message(&format!("room:{}", post.room), id).await?;
            let d = m
                .details
                .filter(|_| !m.recalled)
                .ok_or(Error::Unavailable)?;
            post.reply = Some(Snippet {
                id: d.id,
                author: d.author.id,
                name: d.author.nick,
                excerpt: Quote::excerpt(&m.text),
            });
        }
        Ok(post)
    }
}

/// One ordered submission from a local composer. Image files have already
/// been staged by the host, which cleans them up if submission fails.
pub enum Body {
    Text { text: String, mentions: Vec<String> },
    Rich(Vec<Inline>),
}

impl Body {
    pub async fn submit(
        self,
        db: &History,
        handle: &Handle,
        peer: &Peer,
        room: Option<&RoomTarget>,
        key: &str,
        reply: Option<i64>,
    ) -> Result<()> {
        if let Some(room) = room {
            let (text, mentions, content) = match self {
                Self::Text { text, mentions } => (text, mentions, Content::Text),
                Self::Rich(parts) => (String::new(), vec![], Content::Rich(parts)),
            };
            if key.strip_prefix("room:") != Some(room.id.as_str()) {
                return Err(Error::Invalid("会话不匹配"));
            }
            let post = room.clone().compose(db, text, reply, mentions).await?;
            return Audience::All.publish(handle, post, content).await;
        }
        let quote = ReplyAccess::Local.reply(db, key, reply).await?;
        match self {
            Self::Text { text, .. } => DirectText::new(peer, text, quote).submit(handle).await?,
            Self::Rich(parts) => {
                let device = peer
                    .nwt_uid
                    .clone()
                    .ok_or(Error::Invalid("内网通设备已离线"))?;
                handle.native_rich(peer.addr, device, parts, quote).await?;
            }
        }
        Ok(())
    }
}

#[derive(Deserialize)]
pub struct ForwardSource {
    key: String,
    ids: Vec<i64>,
}
impl ForwardSource {
    pub async fn check(self, db: &History) -> Result<()> {
        if self.ids.is_empty() || self.ids.len() > 20 {
            return Err(Error::Invalid("请选择 1–20 条消息"));
        }
        for id in self.ids {
            if db.get_message(&self.key, id).await?.recalled {
                return Err(Error::Recalled);
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::{Error, ReplyAccess};
    use utalk_core::{Event, Peer};
    use utalk_storage::{
        History,
        journal::{Journal, Notice},
    };

    #[tokio::test]
    async fn quoted_message_respects_grant_window_and_conversation() {
        let dir = tempfile::tempdir().unwrap();
        let db = History::open(&dir.path().join("db")).await.unwrap();
        let mut journal = Journal::new(db.clone(), None);
        let addr = "127.0.0.1:2425".parse().unwrap();
        let mut peer = Peer::nwt_device(addr);
        peer.nwt_uid = Some("a".repeat(32));
        peer.native_chat = true;
        journal.push(Event::Online { peer }).await.unwrap();
        let Some(Notice::Message { key, message }) = journal
            .push(Event::Incoming {
                addr,
                id: 123,
                text: "first\nsecond".into(),
                document: None,
                segment: 0,
            })
            .await
            .unwrap()
        else {
            panic!("missing incoming message")
        };
        let at = message.at;
        let id = Some(message.id);
        let grant = ReplyAccess::GrantedText {
            since: at,
            through: at,
        };
        let quote = grant.reply(&db, &key, id).await.unwrap().unwrap();
        assert_eq!(quote.packet, 123);
        assert!(!quote.mine);
        assert_eq!(quote.excerpt, "first second");
        assert_eq!(
            ReplyAccess::Local.reply(&db, &key, id).await.unwrap(),
            Some(quote)
        );
        assert!(matches!(
            grant.reply(&db, "other", id).await,
            Err(Error::Storage(_))
        ));
        for (since, through) in [(at + 1, at + 10), (at - 20, at - 1)] {
            let grant = ReplyAccess::GrantedText { since, through };
            assert!(matches!(
                grant.reply(&db, &key, id).await,
                Err(Error::Unavailable)
            ));
        }
        journal.finish().await.unwrap();
        db.close().await;
    }
}
