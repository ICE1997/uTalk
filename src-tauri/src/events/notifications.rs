use std::collections::VecDeque;
use utalk_domain::DocumentId;

/// A different conversation can interleave with segments of the same document.
/// Keep only recent conversations and forget a document on plain text.
#[derive(Default)]
pub(super) struct Documents(VecDeque<(String, DocumentId)>);

impl Documents {
    const LIMIT: usize = 64;

    fn continuation(&mut self, key: &str, document: Option<&DocumentId>) -> bool {
        let previous = self
            .0
            .iter()
            .position(|(k, _)| k == key)
            .and_then(|i| self.0.remove(i));
        let Some(document) = document else {
            return false;
        };
        let same = previous.as_ref().is_some_and(|(_, id)| id == document);
        self.0
            .push_front(if let Some(item) = previous.filter(|_| same) {
                item
            } else {
                (key.to_owned(), document.clone())
            });
        self.0.truncate(Self::LIMIT);
        same
    }
}

pub(super) async fn incoming(
    app: &super::AppHandle,
    notice: &super::Notice,
    documents: &mut Documents,
) {
    use crate::{security, tray};
    use tauri::Manager;
    use utalk_storage::History;

    let (key, message) = match notice {
        super::Notice::Message { key, message } => (key, message),
        // 密聊 text never reaches a notification preview.
        super::Notice::Secret { key, .. } => {
            let muted = app.state::<History>().is_muted(key).await.unwrap_or(true);
            return tray::notify(app, !muted, None).await;
        }
        _ => return,
    };
    if message.status.is_some() {
        return;
    }
    let continuation = documents.continuation(
        key,
        message
            .document_id
            .as_ref()
            .filter(|_| message.details.is_none()),
    );
    let muted = continuation || app.state::<History>().is_muted(key).await.unwrap_or(true);
    let preview = (!muted && app.state::<security::Vault>().preview() && !message.text.is_empty())
        .then(|| {
            utalk_domain::faces::flatten(&message.text)
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ")
                .chars()
                .take(72)
                .collect()
        });
    tray::notify(app, !muted, preview).await;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn segments_only_suppress_notifications_within_the_same_conversation() {
        let doc = DocumentId::from_parts(&"a".repeat(32), &"b".repeat(32)).unwrap();
        let mut seen = Documents::default();
        assert!(!seen.continuation("alice", Some(&doc)));
        assert!(!seen.continuation("bob", Some(&doc)));
        assert!(seen.continuation("alice", Some(&doc)));
        assert!(!seen.continuation("alice", None));
        assert!(!seen.continuation("alice", Some(&doc)));
        for n in 0..Documents::LIMIT {
            assert!(!seen.continuation(&n.to_string(), Some(&doc)));
        }
        assert!(!seen.continuation("alice", Some(&doc)));
        assert_eq!(seen.0.len(), Documents::LIMIT);
    }
}
