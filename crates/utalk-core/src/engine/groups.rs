//! Roster, member-scoped transfers and group-specific duplicate keys.
use crate::rooms::Book;
use std::collections::HashMap;
use tokio::time::Instant;

type PostKey = (String, String, String);

#[derive(Default)]
pub(crate) struct Groups {
    pub(crate) book: Book,
    pub(crate) retries: HashMap<String, (Instant, u8)>,
    pub(crate) files: HashMap<String, (String, String)>,
    posts: HashMap<PostKey, Instant>,
}

impl Groups {
    pub(super) fn new(book: Book) -> Self {
        Self {
            book,
            ..Default::default()
        }
    }

    pub(crate) fn seen(&self, key: &PostKey) -> bool {
        self.posts.contains_key(key)
    }
    pub(crate) fn remember(&mut self, key: PostKey) {
        self.posts.insert(key, Instant::now());
    }
    pub(super) fn expire(&mut self, now: Instant) {
        self.posts
            .retain(|_, t| now.duration_since(*t) < super::messaging::DUPLICATE_TTL);
    }
}
