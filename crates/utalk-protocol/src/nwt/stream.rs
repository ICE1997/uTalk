//! Classic TCP stream framing, without I/O. Family 1 carries one file or
//! inline image, family 2 a folder. Every frame starts with three big-endian
//! words: total length (including the prefix), family and kind.
pub mod file;
pub mod folder;
#[cfg(test)]
mod tests;

use thiserror::Error;

/// Length of the length/family/kind prefix shared by both families.
pub const PREFIX: usize = 12;

/// A frame does not match the layout or the transfer it belongs to.
#[derive(Debug, Error, Clone, Copy, PartialEq, Eq)]
#[error("内网通传输数据不匹配")]
pub struct Mismatch;

pub type Result<T> = std::result::Result<T, Mismatch>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Prefix {
    pub len: usize,
    pub family: u32,
    pub kind: u32,
}
impl Prefix {
    pub fn parse(b: &[u8; PREFIX]) -> Self {
        Self {
            len: word(b, 0) as usize,
            family: word(b, 4),
            kind: word(b, 8),
        }
    }
}

fn frame(family: u32, kind: u32, len: usize) -> Vec<u8> {
    let mut b = vec![0; len];
    put(&mut b, 0, len as u32);
    put(&mut b, 4, family);
    put(&mut b, 8, kind);
    b
}
fn put(b: &mut [u8], at: usize, n: u32) {
    b[at..at + 4].copy_from_slice(&n.to_be_bytes())
}
fn put_long(b: &mut [u8], at: usize, n: u64) {
    b[at..at + 8].copy_from_slice(&n.to_be_bytes())
}
// Callers check the frame length before reading a field.
fn word(b: &[u8], at: usize) -> u32 {
    u32::from_be_bytes(b[at..at + 4].try_into().unwrap())
}
fn long(b: &[u8], at: usize) -> u64 {
    u64::from_be_bytes(b[at..at + 8].try_into().unwrap())
}

/// What a peer opens a Classic TCP connection for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Opening {
    File,
    Folder,
    /// A sender dialing back after X_REVERSE_FILE_REQ.
    Reverse,
    /// A folder receiver dialing back after X_REVERSE_FOLDER_REQ.
    FolderReverse,
}
/// Validate the first prefix on an accepted connection. Returns the purpose
/// and the full frame length.
pub fn opening(prefix: &[u8; PREFIX]) -> Result<(Opening, usize)> {
    let p = Prefix::parse(prefix);
    let purpose = match (p.family, p.len, p.kind) {
        (file::FAMILY, file::REQUEST, 1) => Opening::File,
        (file::FAMILY, file::HELLO, 100) => Opening::Reverse,
        (folder::FAMILY, folder::HELLO, 1) => Opening::Folder,
        (folder::FAMILY, folder::REVERSE, 100) => Opening::FolderReverse,
        _ => return Err(Mismatch),
    };
    Ok((purpose, p.len))
}
