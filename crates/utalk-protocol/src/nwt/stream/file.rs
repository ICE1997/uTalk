//! Family 1: a single file or inline image. The receiver connects and sends
//! a request (kind 1), the sender answers with the metadata (kind 2), the
//! receiver names its resume offset (kind 3) and data frames (kind 4) follow.
//!
//! When the receiver cannot reach the sender, it sends X_REVERSE_FILE_REQ
//! with a task number of its own. The sender dials the receiver's reverse
//! port and speaks first with a hello (kind 100) carrying that number. The
//! receiver then sends the usual request on the same socket.
use super::{Mismatch, PREFIX, Prefix, Result, frame, long, put, put_long, word};

pub const FAMILY: u32 = 1;
/// Length of the opening request.
pub const REQUEST: usize = 500;
/// Length of the reverse hello.
pub const HELLO: usize = 560;
/// Length of the metadata and resume frames.
pub const CONTROL: usize = 108;
/// Header length of a data frame. Payload starts here.
pub const DATA: usize = 100;
/// Largest frame accepted from a peer.
pub const MAX_FRAME: usize = 0x80000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u32)]
pub enum Kind {
    Request = 1,
    Meta = 2,
    Resume = 3,
    Data = 4,
    Reverse = 100,
}

const FID: usize = 52;
const SECOND: usize = 60;
const THIRD: usize = 68;
const LENGTH: usize = 76;

/// Header with up to three 64-bit fields at offset 52.
fn header(kind: Kind, length: usize, fields: &[u64]) -> Vec<u8> {
    let mut b = frame(FAMILY, kind as u32, length);
    for (i, value) in fields.iter().enumerate() {
        put_long(&mut b, FID + 8 * i, *value);
    }
    b
}

/// Validate a family 1 prefix. `exact` 0 accepts any length from a data
/// header to [`MAX_FRAME`]. Returns the full frame length.
pub fn check_prefix(prefix: &[u8; PREFIX], kind: Kind, exact: usize) -> Result<usize> {
    let p = Prefix::parse(prefix);
    if !(DATA..=MAX_FRAME).contains(&p.len)
        || (exact != 0 && p.len != exact)
        || p.family != FAMILY
        || p.kind != kind as u32
    {
        return Err(Mismatch);
    }
    Ok(p.len)
}

pub fn request(fid: u64) -> Vec<u8> {
    header(Kind::Request, REQUEST, &[fid])
}
/// The requested file ID. Zero never names a file.
pub fn parse_request(b: &[u8]) -> Result<u64> {
    if b.len() != REQUEST {
        return Err(Mismatch);
    }
    match long(b, FID) {
        0 => Err(Mismatch),
        fid => Ok(fid),
    }
}

/// The sender's first frame on a reverse connection, echoing the
/// receiver's task number. Windows Classic leaves junk in the other bytes.
pub fn hello(task: u64) -> Vec<u8> {
    header(Kind::Reverse, HELLO, &[task])
}
/// The task number of a reverse hello. Zero is never a task.
pub fn parse_hello(b: &[u8]) -> Result<u64> {
    if b.len() != HELLO {
        return Err(Mismatch);
    }
    match long(b, FID) {
        0 => Err(Mismatch),
        task => Ok(task),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Meta {
    pub fid: u64,
    pub size: u64,
    pub modified: u64,
}
pub fn meta(m: Meta) -> Vec<u8> {
    header(Kind::Meta, CONTROL, &[m.fid, m.size, m.modified])
}
pub fn parse_meta(b: &[u8]) -> Result<Meta> {
    if b.len() != CONTROL {
        return Err(Mismatch);
    }
    Ok(Meta {
        fid: long(b, FID),
        size: long(b, SECOND),
        modified: long(b, THIRD),
    })
}

/// Windows Classic fills the bytes after the offset. They carry no meaning.
pub fn resume(fid: u64, offset: u64) -> Vec<u8> {
    header(Kind::Resume, CONTROL, &[fid, offset])
}
/// Returns `(fid, offset)`.
pub fn parse_resume(b: &[u8]) -> Result<(u64, u64)> {
    if b.len() != CONTROL {
        return Err(Mismatch);
    }
    Ok((long(b, FID), long(b, SECOND)))
}

/// A data frame for `payload` bytes at `offset`. The payload area starting at
/// [`DATA`] is zeroed for the caller to fill.
pub fn data(fid: u64, size: u64, offset: u64, payload: usize) -> Vec<u8> {
    let mut b = header(Kind::Data, DATA + payload, &[fid, size, offset]);
    put(&mut b, LENGTH, payload as u32);
    b
}
/// The payload of a data frame, if it continues this file exactly at `offset`.
pub fn parse_data(b: &[u8], fid: u64, size: u64, offset: u64) -> Result<&[u8]> {
    if b.len() < DATA {
        return Err(Mismatch);
    }
    let n = word(b, LENGTH) as usize;
    if long(b, FID) != fid
        || long(b, SECOND) != size
        || long(b, THIRD) != offset
        || n == 0
        || n != b.len() - DATA
        || n as u64 > size.saturating_sub(offset)
    {
        return Err(Mismatch);
    }
    Ok(&b[DATA..])
}
