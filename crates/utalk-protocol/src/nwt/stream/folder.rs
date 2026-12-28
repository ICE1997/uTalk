//! Family 2: a folder. The same records also run inside the authenticated
//! channel between uTalk peers. Paths are UTF-16LE in a 600-byte field,
//! every number is big-endian.
//!
//! The sender connects to the receiver and opens with a hello (kind 1).
//! When it cannot reach the receiver it sends X_REVERSE_FOLDER_REQ with the
//! folder's TASK_ID. The receiver then dials the sender's folder reverse port
//! and speaks first with a reverse hello (kind 100) naming that task; the
//! sender answers with the usual hello on the same socket.
use super::{Mismatch, PREFIX, Result, frame as raw, long, put, put_long, word};

pub const FAMILY: u32 = 2;
pub const HELLO: usize = 684;
/// Length of the reverse hello (Classic FUN_006561c0 / FUN_0064aa60).
pub const REVERSE: usize = 1132;
pub const REPLY: usize = 672;
/// Fixed part of a list (kind 3) or request (kind 4) frame.
pub const LIST: usize = 76;
/// One list row.
pub const ENTRY: usize = 635;
/// One request row.
pub const ROW: usize = 26;
/// Most rows a peer may send in one list.
pub const MAX_ROWS: usize = 100;
pub const MAX_FRAME: usize = LIST + MAX_ROWS * ENTRY;
/// Header length of a data (kind 5) frame. Payload starts here.
pub const DATA: usize = 54;
pub const ACK: usize = 58;
pub const END: usize = 72;
const PATH: usize = 600;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u32)]
pub enum Kind {
    Hello = 1,
    Reply = 2,
    List = 3,
    Request = 4,
    Data = 5,
    Ack = 6,
    End = 7,
    Finish = 8,
    Reverse = 100,
}

pub fn frame(kind: Kind, len: usize) -> Vec<u8> {
    raw(FAMILY, kind as u32, len)
}
/// Check a complete frame against its kind and length bounds.
pub fn check(b: &[u8], kind: Kind, min: usize, max: usize) -> Result<()> {
    if !(min..=max).contains(&b.len())
        || b.len() < PREFIX
        || word(b, 0) as usize != b.len()
        || word(b, 4) != FAMILY
        || word(b, 8) != kind as u32
    {
        return Err(Mismatch);
    }
    Ok(())
}

fn wide(b: &mut [u8], s: &str) {
    for (p, u) in b[..PATH]
        .as_chunks_mut::<2>()
        .0
        .iter_mut()
        .zip(s.encode_utf16())
    {
        p.copy_from_slice(&u.to_le_bytes())
    }
}
/// A NUL-terminated, nonempty path. A full field has no terminator.
pub fn string(b: &[u8]) -> Result<String> {
    let v: Vec<_> = b[..PATH]
        .as_chunks::<2>()
        .0
        .iter()
        .map(|u| u16::from_le_bytes([u[0], u[1]]))
        .take_while(|u| *u != 0)
        .collect();
    if v.is_empty() || v.len() == PATH / 2 {
        return Err(Mismatch);
    }
    String::from_utf16(&v).map_err(|_| Mismatch)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hello {
    pub task: String,
    pub entries: usize,
    pub total: u64,
}
impl Hello {
    pub fn encode(&self) -> Vec<u8> {
        let mut b = frame(Kind::Hello, HELLO);
        wide(&mut b[32..], &self.task);
        put(&mut b, 632, self.entries as u32);
        put_long(&mut b, 636, self.total);
        b
    }
    /// Layout only. The caller bounds `entries` and `total`.
    pub fn parse(b: &[u8]) -> Result<Self> {
        if b.len() != HELLO {
            return Err(Mismatch);
        }
        Ok(Self {
            task: string(&b[32..])?,
            entries: word(b, 632) as usize,
            total: long(b, 636),
        })
    }
}

/// The receiver's first frame on a reverse connection: the task string at
/// 32, zeros elsewhere.
pub fn reverse_hello(task: &str) -> Vec<u8> {
    let mut b = frame(Kind::Reverse, REVERSE);
    wide(&mut b[32..], task);
    b
}
/// The task named by a reverse hello.
pub fn reverse_task(b: &[u8]) -> Result<String> {
    if b.len() != REVERSE {
        return Err(Mismatch);
    }
    string(&b[32..])
}

pub fn reply(task: &str) -> Vec<u8> {
    let mut b = frame(Kind::Reply, REPLY);
    wide(&mut b[32..], task);
    b
}
pub fn reply_task(b: &[u8]) -> Result<String> {
    if b.len() != REPLY {
        return Err(Mismatch);
    }
    string(&b[32..])
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub path: String,
    pub directory: bool,
    pub index: u32,
    pub size: u64,
    /// Seconds since the Unix epoch.
    pub modified: u64,
}

pub fn list(entries: &[Entry]) -> Vec<u8> {
    let mut b = frame(Kind::List, LIST + entries.len() * ENTRY);
    put(&mut b, 32, entries.len() as u32);
    for (i, e) in entries.iter().enumerate() {
        let row = &mut b[LIST + i * ENTRY..];
        wide(row, &e.path);
        row[600] = if e.directory { 2 } else { 1 };
        put(row, 601, e.index);
        put_long(row, 605, e.size);
        put_long(row, 613, e.modified);
        put(row, 621, u32::from(e.size == 0));
    }
    b
}
/// Decode a list. Rows must be numbered from `first`, carry a consistent
/// empty flag and directories must be empty.
pub fn parse_list(b: &[u8], first: usize, left: usize) -> Result<Vec<Entry>> {
    if b.len() < LIST {
        return Err(Mismatch);
    }
    let n = word(b, 32) as usize;
    if n > left || n > MAX_ROWS || LIST + n * ENTRY != b.len() {
        return Err(Mismatch);
    }
    b[LIST..]
        .as_chunks::<ENTRY>()
        .0
        .iter()
        .enumerate()
        .map(|(i, row)| {
            let directory = match row[600] {
                1 => false,
                2 => true,
                _ => return Err(Mismatch),
            };
            let index = word(row, 601);
            let size = long(row, 605);
            if index as usize != first + i
                || word(row, 621) != u32::from(size == 0)
                || (directory && size > 0)
            {
                return Err(Mismatch);
            }
            Ok(Entry {
                path: string(row)?,
                directory,
                index,
                size,
                modified: long(row, 613),
            })
        })
        .collect()
}

/// The receiver's answer for one list row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Request {
    pub index: u32,
    pub offset: u64,
    /// The receiver already holds the whole file.
    pub skip: bool,
}
pub fn request(rows: &[Request]) -> Vec<u8> {
    let mut b = frame(Kind::Request, LIST + rows.len() * ROW);
    put(&mut b, 32, rows.len() as u32);
    for (i, r) in rows.iter().enumerate() {
        let at = LIST + i * ROW;
        put(&mut b, at, r.index);
        put_long(&mut b, at + 4, r.offset);
        put(&mut b, at + 12, u32::from(r.skip));
    }
    b
}
/// Rows are returned raw. A skip word other than 0 or 1 is rejected.
pub fn parse_request(b: &[u8], rows: usize) -> Result<Vec<Request>> {
    if b.len() != LIST + rows * ROW || word(b, 32) as usize != rows {
        return Err(Mismatch);
    }
    b[LIST..]
        .as_chunks::<ROW>()
        .0
        .iter()
        .map(|row| {
            let skip = match word(row, 12) {
                0 => false,
                1 => true,
                _ => return Err(Mismatch),
            };
            Ok(Request {
                index: word(row, 0),
                offset: long(row, 4),
                skip,
            })
        })
        .collect()
}

/// Operation in a data frame header.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u32)]
pub enum Op {
    Bytes = 0,
    Skip = 1,
    Start = 2,
}
/// A data frame with `len` payload bytes after [`DATA`]. A marker (start or
/// skip) has length 1 and a single zero payload byte.
pub fn data(index: u32, op: Op, len: usize) -> Vec<u8> {
    let mut b = frame(Kind::Data, DATA + len);
    put(&mut b, 32, index);
    put(&mut b, 36, len as u32);
    put(&mut b, 40, op as u32);
    b
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DataHeader {
    pub index: u32,
    pub len: u32,
    pub op: u32,
}
pub fn parse_data(b: &[u8]) -> Result<DataHeader> {
    if b.len() < DATA {
        return Err(Mismatch);
    }
    Ok(DataHeader {
        index: word(b, 32),
        len: word(b, 36),
        op: word(b, 40),
    })
}

/// Progress for one entry. `skip` echoes the request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Ack {
    pub index: u32,
    pub done: u64,
    pub skip: u32,
}
pub fn ack(a: Ack) -> Vec<u8> {
    let mut b = frame(Kind::Ack, ACK);
    put(&mut b, 32, a.index);
    put_long(&mut b, 36, a.done);
    put(&mut b, 44, a.skip);
    b
}
pub fn parse_ack(b: &[u8]) -> Result<Ack> {
    if b.len() != ACK {
        return Err(Mismatch);
    }
    Ok(Ack {
        index: word(b, 32),
        done: long(b, 36),
        skip: word(b, 44),
    })
}

/// The sender has listed every entry.
pub fn end() -> Vec<u8> {
    frame(Kind::End, END)
}
/// The receiver has published the folder.
pub fn finish() -> Vec<u8> {
    frame(Kind::Finish, END)
}
