//! Local correlation keys for Classic documents. The wire ID and sender
//! are fixed-width, including for historical SQLite message rows.
use serde::Serialize;

/// Direction is relative to the local endpoint. Never transmit a SQLite id.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Quote {
    pub packet: u64,
    pub mine: bool,
    pub excerpt: String,
    #[serde(skip)]
    pub local: Option<i64>,
}
impl Quote {
    pub fn excerpt(text: &str) -> String {
        crate::faces::flatten(text)
            .replace(['\r', '\n'], " ")
            .chars()
            .take(120)
            .collect()
    }
    pub fn plain(&self, body: &str) -> String {
        format!("> {}\n{}", self.excerpt, body)
    }
}

pub fn valid_id(s: &str) -> bool {
    s.len() == 32
        && s.bytes()
            .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(transparent)]
pub struct DocumentId(String);

impl DocumentId {
    pub fn from_parts(uid: &str, doc: &str) -> Option<Self> {
        let hex = |s: &str| s.len() == 32 && s.bytes().all(|c| c.is_ascii_hexdigit());
        (hex(uid) && hex(doc)).then(|| Self(format!("nwt:{uid}:{doc}")))
    }

    pub fn parse(device: &str) -> Option<Self> {
        let mut fields = device.strip_prefix("nwt:")?.split(':');
        let id = Self::from_parts(fields.next()?, fields.next()?)?;
        if let Some(segment) = fields.next() {
            let digits = segment.strip_prefix('t')?;
            if !digits
                .as_bytes()
                .first()
                .is_some_and(|b| matches!(b, b'1'..=b'9'))
                || digits.parse::<u16>().is_err()
                || fields.next().is_some()
            {
                return None;
            }
        }
        Some(id)
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn segment(&self, position: u16) -> String {
        if position == 0 {
            self.0.clone()
        } else {
            format!("{}:t{position}", self.0)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_segments_share_one_document_but_not_an_address() {
        let uid = "a".repeat(32);
        let doc = "b".repeat(32);
        let id = DocumentId::from_parts(&uid, &doc).unwrap();
        assert_eq!(id.as_str().len(), 69);
        assert_eq!(id.segment(0), format!("nwt:{uid}:{doc}"));
        for n in [0, 1, 65535] {
            assert_eq!(DocumentId::parse(&id.segment(n)).as_ref(), Some(&id));
        }
        for bad in [
            "nwt:127.0.0.1:2425",
            "nwt:x:y",
            &format!("{}:t3:other", id.as_str()),
            &format!("{}:t+2", id.as_str()),
            &format!("{}:t02", id.as_str()),
            &format!("{}:t0", id.as_str()),
            &format!("{}:t65536", id.as_str()),
        ] {
            assert!(DocumentId::parse(bad).is_none());
        }
        assert!(DocumentId::from_parts(&uid, &"z".repeat(32)).is_none());
    }
}
