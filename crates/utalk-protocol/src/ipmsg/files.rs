//! IPMsg regular and clipboard files. Wire names are never paths.
use super::{Charset, Error, decode_text, legacy, number};
use utalk_domain::FileMeta;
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

pub(crate) fn encode(meta: &FileMeta, charset: Charset) -> Result<Vec<u8>, Error> {
    meta.validate()?;
    let attr = if meta.image { "20:8=0" } else { "1" };
    let line = format!(
        "{}:{}:{:x}:{:x}:{attr}:\x07",
        meta.id, meta.name, meta.size, meta.modified
    );
    match charset {
        Charset::Gbk => legacy(&line),
        Charset::Utf8 => Ok(line.into_bytes()),
    }
}

pub(crate) fn parse(bytes: &[u8], charset: Charset) -> Result<Vec<FileMeta>, Error> {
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
        let meta = FileMeta {
            id,
            name,
            size,
            modified,
            image,
        };
        meta.validate()?;
        if out.len() >= 32 || out.iter().any(|m: &FileMeta| m.id == meta.id) {
            return Err(Error::Invalid);
        }
        out.push(meta)
    }
    if out.is_empty() {
        return Err(Error::Invalid);
    }
    Ok(out)
}
