//! Resolve reply and forwarding sources at submission time, under the original conversation.
use serde::Deserialize;
use utalk_domain::Quote;
use utalk_storage::History;

fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}

pub async fn reply(db: &History, key: &str, id: Option<i64>) -> Result<Option<Quote>, String> {
    let Some(id) = id else {
        return Ok(None);
    };
    quote_for(db, key, id).await.map(Some)
}

pub async fn quote_for(db: &History, key: &str, id: i64) -> Result<Quote, String> {
    let original = db.get_message(key, id).await.map_err(err)?;
    if original.recalled {
        return Err("原消息已撤回".into());
    }
    Ok(Quote {
        packet: original.packet.parse().map_err(err)?,
        mine: original.status.is_some(),
        excerpt: Quote::excerpt(&original.text),
        local: Some(id),
    })
}

#[derive(Deserialize)]
pub struct ForwardSource {
    key: String,
    ids: Vec<i64>,
}
impl ForwardSource {
    pub async fn check(self, db: &History) -> Result<(), String> {
        if self.ids.is_empty() || self.ids.len() > 20 {
            return Err("请选择 1–20 条消息".into());
        }
        for id in self.ids {
            if db.get_message(&self.key, id).await.map_err(err)?.recalled {
                return Err("原消息已撤回".into());
            }
        }
        Ok(())
    }
}
