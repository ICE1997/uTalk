//! Recall eligibility and routing live with the handoff that serializes retries.
use crate::{Error, Result, room_text};
use std::time::{SystemTime, UNIX_EPOCH};
use utalk_core::Handle;
use utalk_storage::{History, Message};

#[derive(Debug, PartialEq)]
enum Target {
    Native {
        uid: String,
        document: String,
    },
    Message {
        room: Option<String>,
        id: String,
        peers: Vec<String>,
    },
}

fn resolve(key: &str, message: Message, now: i64) -> Result<Target> {
    if message.status.is_none() || message.recalled || now.saturating_sub(message.at) >= 120_000 {
        return Err(Error::RecallDenied);
    }
    let native = message
        .document_id
        .as_ref()
        .and_then(|id| id.as_str().strip_prefix("nwt:"))
        .and_then(|id| id.split_once(':'));
    if let Some(item) = &message.transfer {
        let doc = if key.starts_with("room:nwt:") {
            message
                .details
                .as_ref()
                .map(|d| d.document.as_deref().unwrap_or(&d.id))
        } else if message.details.is_none() && item.file.image && !item.folder {
            native.map(|(_, doc)| doc)
        } else {
            None
        };
        if doc.is_none() || item.classic_document.as_deref() != doc {
            return Err(Error::RecallDenied);
        }
    }
    if let Some(d) = message.details {
        let room = key
            .strip_prefix("room:")
            .ok_or(Error::Invalid("会话不匹配"))?;
        return Ok(Target::Message {
            room: Some(room.to_owned()),
            id: d.document.unwrap_or(d.id),
            peers: d
                .deliveries
                .into_iter()
                .filter(|d| d.status != "offline")
                .map(|d| d.member.id)
                .collect(),
        });
    }
    if let Some((uid, document)) = native {
        return Ok(Target::Native {
            uid: uid.to_owned(),
            document: document.to_owned(),
        });
    }
    let device = message
        .device
        .filter(|d| !d.starts_with("nwt:"))
        .ok_or(Error::Invalid("原客户端不支持撤回"))?;
    Ok(Target::Message {
        room: None,
        id: message.packet,
        peers: vec![device],
    })
}

pub async fn recall(
    handoffs: &crate::Handoffs,
    db: &History,
    handle: &Handle,
    key: &str,
    id: i64,
) -> Result<()> {
    // A retry can have reached the actor before its receipt was journaled.
    // Hold this guard through both handoff and invalidation of later retries.
    let _guard = if key.starts_with("room:") {
        let guard = room_text::handoff(handoffs, id).await;
        if db.room_text_submitting(id).await? {
            return Err(Error::Submitting);
        }
        Some(guard)
    } else {
        None
    };
    let message = db.get_message(key, id).await?;
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64;
    match resolve(key, message, now)? {
        Target::Native { uid, document } => {
            let addr = db.classic_endpoint(key, &uid).await?;
            handle.recall_native(addr, uid, document).await?;
        }
        Target::Message {
            room,
            id: target,
            peers,
        } => {
            handle.recall(room, target, peers).await?;
            if key.starts_with("room:") {
                db.stop_room_text(key, id).await?;
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{Error, Message, Target, resolve};
    use utalk_domain::DocumentId;

    #[test]
    fn direct_recall_uses_the_original_document_and_expires_at_two_minutes() {
        let uid = "a".repeat(32);
        let document = "b".repeat(32);
        let id = DocumentId::from_parts(&uid, &document).unwrap();
        let mut m = Message {
            device: Some(id.segment(2)),
            document_id: Some(id),
            details: None,
            recalled: false,
            id: 42,
            packet: "200".into(),
            text: "segment".into(),
            original_text: None,
            starred: false,
            quote: None,
            at: 100,
            status: Some("delivered".into()),
            transfer: None,
        };
        assert_eq!(
            resolve("direct", m.clone(), 120_099).unwrap(),
            Target::Native { uid, document }
        );
        assert!(matches!(
            resolve("direct", m.clone(), 120_100),
            Err(Error::RecallDenied)
        ));
        m.status = None;
        assert!(matches!(
            resolve("direct", m, 200),
            Err(Error::RecallDenied)
        ));
    }
}
