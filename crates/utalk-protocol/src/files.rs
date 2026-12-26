//! IPMsg regular and clipboard files. Wire names are never paths.
use super::{Charset, Error, decode_text, legacy, number};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct FileMeta {
    pub id: u32,
    pub name: String,
    pub size: u64,
    pub modified: u64,
    pub image: bool,
}

fn hex(s: &str) -> Result<u64, Error> {
    if s.is_empty() || !s.bytes().all(|c| c.is_ascii_hexdigit()) {
        return Err(Error::Invalid);
    }
    u64::from_str_radix(s, 16).map_err(|_| Error::Invalid)
}

pub(crate) fn rejection(data: &[u8]) -> Result<(u64, u32), Error> {
    // ShiYeLine sends two notifications. Only use the unambiguous version 1
    // frame (hex packet, NUL, hex file, NUL), never split concatenated decimals.
    let raw = std::str::from_utf8(data).map_err(|_| Error::Invalid)?;
    let (packet, file) = raw
        .strip_suffix('\0')
        .and_then(|s| s.split_once('\0'))
        .ok_or(Error::Invalid)?;
    Ok((
        hex(packet)?,
        hex(file)?.try_into().map_err(|_| Error::Invalid)?,
    ))
}

pub(crate) fn request(data: &[u8]) -> Result<(u64, u32, u64), Error> {
    let raw = std::str::from_utf8(data).map_err(|_| Error::Invalid)?;
    let mut it = raw.split(':');
    let packet = hex(it.next().ok_or(Error::Invalid)?)?;
    let file = hex(it.next().ok_or(Error::Invalid)?)?
        .try_into()
        .map_err(|_| Error::Invalid)?;
    let offset = hex(it.next().ok_or(Error::Invalid)?)?;
    if it.any(|v| !v.is_empty()) {
        return Err(Error::Invalid);
    }
    Ok((packet, file, offset))
}

impl FileMeta {
    pub fn validate(&self) -> Result<(), Error> {
        let name = &self.name;
        let stem = name
            .split('.')
            .next()
            .unwrap_or_default()
            .trim_end()
            .to_ascii_uppercase();
        let device = matches!(
            stem.as_str(),
            "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
        ) || ["COM", "LPT"].iter().any(|prefix| {
            stem.strip_prefix(prefix).is_some_and(|suffix| {
                suffix.chars().count() == 1 && "0123456789¹²³".contains(suffix)
            })
        });
        if name.trim().is_empty()
            || name.ends_with([' ', '.'])
            || name.encode_utf16().count() > 240
            || name.contains(['/', '\\', ':', '<', '>', '"', '|', '?', '*'])
            || name.chars().any(|c| {
                c.is_control() || matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}')
            })
            || device
            || self.size > 9_007_199_254_740_991
        {
            return Err(Error::FileName);
        }
        Ok(())
    }

    pub(crate) fn encode(&self, charset: Charset) -> Result<Vec<u8>, Error> {
        self.validate()?;
        let attr = if self.image { "20:8=0" } else { "1" };
        let line = format!(
            "{}:{}:{:x}:{:x}:{attr}:\x07",
            self.id, self.name, self.size, self.modified
        );
        match charset {
            Charset::Gbk => legacy(&line),
            Charset::Utf8 => Ok(line.into_bytes()),
        }
    }

    pub(crate) fn parse(bytes: &[u8], charset: Charset) -> Result<Vec<Self>, Error> {
        let list = decode_text(bytes, charset)?;
        let mut out = Vec::new();
        for entry in list.split('\x07').filter(|s| !s.is_empty()) {
            let mut fields = entry.strip_prefix(':').unwrap_or(entry).split(':');
            let mut next = || fields.next().ok_or(Error::Invalid);
            let id = number(next()?.as_bytes())?
                .try_into()
                .map_err(|_| Error::Invalid)?;
            let name = next()?.to_owned();
            let size = hex(next()?)?;
            let modified = hex(next()?)?;
            let image = match hex(next()?)? & 255 {
                1 => false,
                0x20 => true,
                _ => return Err(Error::Unsupported),
            };
            let meta = Self {
                id,
                name,
                size,
                modified,
                image,
            };
            meta.validate()?;
            if out.len() >= 32 || out.iter().any(|m: &Self| m.id == meta.id) {
                return Err(Error::Invalid);
            }
            out.push(meta)
        }
        if out.is_empty() {
            return Err(Error::Invalid);
        }
        Ok(out)
    }
}
