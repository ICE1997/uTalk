//! 内网通 built-in faces inside message text.
//!
//! A face travels through history, events and the outbox as an inline token,
//! `[表情:<32 lowercase hex>]`, so no table or IPC type changes. Every view
//! that cannot draw it shows [`FALLBACK`] instead, through [`flatten`].
use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::{OnceLock, RwLock};

pub const FALLBACK: &str = "[表情]";
const OPEN: &str = "[表情:";
const LEN: usize = OPEN.len() + 32 + 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Segment<'a> {
    Text(&'a str),
    /// Lowercase 32-hex digest.
    Face(&'a str),
}

/// The token for a lowercase 32-hex digest. Returns None for anything else.
pub fn token(digest: &str) -> Option<String> {
    is_digest(digest).then(|| format!("{OPEN}{digest}]"))
}

pub fn is_digest(s: &str) -> bool {
    s.len() == 32
        && s.bytes()
            .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
}

fn face_at(text: &str, at: usize) -> Option<&str> {
    let rest = text.get(at..)?;
    let digest = rest.strip_prefix(OPEN)?.get(..33)?;
    (digest.ends_with(']') && is_digest(&digest[..32])).then(|| &digest[..32])
}

/// Text and faces in order. Empty text runs are skipped.
pub fn split(text: &str) -> Vec<Segment<'_>> {
    let mut out = vec![];
    let mut start = 0;
    let mut from = 0;
    while let Some(i) = text[from..].find(OPEN).map(|i| i + from) {
        if let Some(digest) = face_at(text, i) {
            if i > start {
                out.push(Segment::Text(&text[start..i]));
            }
            out.push(Segment::Face(digest));
            start = i + LEN;
            from = start;
        } else {
            from = i + OPEN.len();
        }
    }
    if start < text.len() {
        out.push(Segment::Text(&text[start..]));
    }
    out
}

pub fn contains(text: &str) -> bool {
    text.contains(OPEN) && split(text).iter().any(|s| matches!(s, Segment::Face(_)))
}

fn replace(text: &str, mut face: impl FnMut(&str) -> String) -> Cow<'_, str> {
    if !contains(text) {
        return Cow::Borrowed(text);
    }
    let mut out = String::with_capacity(text.len());
    for segment in split(text) {
        match segment {
            Segment::Text(t) => out.push_str(t),
            Segment::Face(d) => out.push_str(&face(d)),
        }
    }
    Cow::Owned(out)
}

/// Previews, notifications, search snippets, excerpts and MCP.
pub fn flatten(text: &str) -> Cow<'_, str> {
    replace(text, |_| FALLBACK.to_owned())
}

/// Characters as the recipient counts them: one per face.
pub fn visible_len(text: &str) -> usize {
    split(text)
        .iter()
        .map(|s| match s {
            Segment::Text(t) => t.chars().count(),
            Segment::Face(_) => 1,
        })
        .sum()
}

fn names() -> &'static RwLock<HashMap<String, String>> {
    static NAMES: OnceLock<RwLock<HashMap<String, String>>> = OnceLock::new();
    NAMES.get_or_init(Default::default)
}

/// Install the imported face names (digest → Tips). Replaces the old set.
pub fn set_names(map: HashMap<String, String>) {
    *names().write().unwrap() = map;
}

pub fn name(digest: &str) -> Option<String> {
    names().read().unwrap().get(digest).cloned()
}

/// Digest ↔ file name in 内网通's Emotion folder (such as `101.gif`), which
/// is what 3.4.3055 puts on the wire for a built-in face.
#[derive(Default)]
struct Files {
    by_digest: HashMap<String, String>,
    by_file: HashMap<String, String>,
}

fn files() -> &'static RwLock<Files> {
    static FILES: OnceLock<RwLock<Files>> = OnceLock::new();
    FILES.get_or_init(Default::default)
}

/// Install the imported file names (digest → file name). Replaces the old set.
pub fn set_files(map: HashMap<String, String>) {
    let by_file = map
        .iter()
        .map(|(d, f)| (f.to_ascii_lowercase(), d.clone()))
        .collect();
    *files().write().unwrap() = Files {
        by_digest: map,
        by_file,
    };
}

/// Install the imported face Ids from Emotion.xml (Id → digest).
pub fn set_ids(map: HashMap<u32, String>) {
    *ids().write().unwrap() = map;
}

fn ids() -> &'static RwLock<HashMap<u32, String>> {
    static IDS: OnceLock<RwLock<HashMap<u32, String>>> = OnceLock::new();
    IDS.get_or_init(Default::default)
}

/// The digest for a face Id, which 3.4.3055 sends for its built-in faces.
pub fn by_id(id: u32) -> Option<String> {
    ids().read().unwrap().get(&id).cloned()
}

/// The file name 内网通 knows a face by.
pub fn file(digest: &str) -> Option<String> {
    files().read().unwrap().by_digest.get(digest).cloned()
}

/// The digest for a file name as 内网通 sends it. Ignores case and any folder.
pub fn by_file(name: &str) -> Option<String> {
    let base = name.rsplit(['\\', '/']).next().unwrap_or(name);
    files()
        .read()
        .unwrap()
        .by_file
        .get(&base.trim().to_ascii_lowercase())
        .cloned()
}

/// For peers that cannot draw faces (uTalk, IPMsg): `[微笑]`, or
/// [`FALLBACK`] when the face is not in the imported library.
pub fn plain(text: &str) -> Cow<'_, str> {
    replace(text, |d| {
        name(d).map_or_else(|| FALLBACK.to_owned(), |n| format!("[{n}]"))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    const D: &str = "9192084c38f8edfb1579381efd8ad654";

    #[test]
    fn splits_and_flattens_tokens() {
        let text = format!("早{}好[表情:{}]x[表情:zz]", token(D).unwrap(), D);
        assert_eq!(
            split(&text),
            [
                Segment::Text("早"),
                Segment::Face(D),
                Segment::Text("好"),
                Segment::Face(D),
                Segment::Text("x[表情:zz]"),
            ]
        );
        assert_eq!(flatten(&text), "早[表情]好[表情]x[表情:zz]");
        assert_eq!(
            visible_len(&text),
            1 + 1 + 1 + 1 + "x[表情:zz]".chars().count()
        );
        assert!(matches!(flatten("plain"), Cow::Borrowed(_)));
        assert!(!contains("[表情:ABCDEF]"));
        assert_eq!(token(&D.to_uppercase()), None);
    }

    #[test]
    fn upper_case_and_truncated_tokens_stay_text() {
        let upper = format!("[表情:{}]", D.to_uppercase());
        assert_eq!(split(&upper), [Segment::Text(&upper)]);
        let cut = format!("[表情:{}", D);
        assert_eq!(split(&cut), [Segment::Text(&cut)]);
    }

    #[test]
    fn files_map_both_ways() {
        set_files(HashMap::from([(D.to_owned(), "101.gif".to_owned())]));
        assert_eq!(file(D).as_deref(), Some("101.gif"));
        assert_eq!(by_file("101.GIF").as_deref(), Some(D));
        assert_eq!(by_file("Emotion\\101.gif").as_deref(), Some(D));
        assert_eq!(by_file("102.gif"), None);
        set_ids(HashMap::from([(1251, D.to_owned())]));
        assert_eq!(by_id(1251).as_deref(), Some(D));
        assert_eq!(by_id(1252), None);
    }

    #[test]
    fn plain_uses_names() {
        let other = "0".repeat(32);
        set_names(HashMap::from([(D.to_owned(), "微笑".to_owned())]));
        let text = format!("{}{}", token(D).unwrap(), token(&other).unwrap());
        assert_eq!(plain(&text), "[微笑][表情]");
    }
}
