//! Bridge Classic control messages into the existing transfer queue.
//! Only the engine's current peer and port can route a transfer.
mod control;
mod incoming;
mod offers;
mod rich;
mod streams;

use crate::{Addr, Engine, Error, Result, Route, Transfer, classic::directory};
pub(crate) use rich::Prepared;
#[cfg(test)]
pub(super) use streams::reverse_port;
use uuid::Uuid;

fn packet_id() -> u64 {
    (Uuid::new_v4().as_u128() as u64 & ((1 << 61) - 1)) | (1 << 61)
}

/// Files send their own invitation. Images must always append to a document.
pub(super) enum Destination<'a> {
    File,
    DirectImage {
        receipt_id: u64,
        digest: [u8; 16],
        parts: &'a mut Vec<serde_json::Value>,
    },
    GroupImage {
        digest: [u8; 16],
        parts: &'a mut Vec<serde_json::Value>,
    },
}

/// An outgoing direct 内网通 image that completed or expired. 内网通 keeps
/// serving the images it sent for the rest of its process, so a receiver
/// whose pull failed can ask again. Only its own IP is answered, and only
/// while the file still matches what was sent.
#[derive(Clone)]
pub(super) struct Served {
    pub(super) ip: std::net::Ipv4Addr,
    pub(super) fid: u64,
    pub(super) path: std::path::PathBuf,
    pub(super) size: u64,
    pub(super) modified: u64,
    pub(super) digest: [u8; 16],
}

#[derive(Clone)]
pub(super) struct Native {
    pub(super) device: String,
    pub(super) share: Option<String>,
    pub(super) port: u16,
    pub(super) folder: Option<String>,
    pub(super) fid: u64,
    pub(super) digest: Option<[u8; 16]>,
    /// A 重新接收 attempt: a sender that closes without metadata no longer
    /// has the image.
    pub(super) retry: bool,
}

impl Engine {
    pub(crate) fn native_route(&self, addr: Addr, uid: &str) -> Result<(&directory::Worker, u16)> {
        self.native_endpoint(addr, uid, false)
    }
    pub(crate) fn native_endpoint(
        &self,
        addr: Addr,
        uid: &str,
        folder: bool,
    ) -> Result<(&directory::Worker, u16)> {
        let peer = &self.peers.get(&addr).ok_or(Error::Offline)?.0;
        let port = match Route::checked(peer, &self.security.policy)? {
            Route::Classic(classic) => classic.endpoint(uid, folder)?,
            // Plaintext Classic transfers never reach a keyed peer.
            Route::Secure { .. } => return Err(Error::Identity),
            Route::IpMsg => return Err(Error::Offline),
        };
        let service = self
            .discovery
            .native
            .as_ref()
            .and_then(|n| n.service(*addr.ip(), uid))
            .ok_or(Error::Offline)?;
        Ok((service, port))
    }
    /// A dual-protocol peer advertises separate endpoints for classic groups.
    /// Never enable plaintext direct offers or chat based on group capability.
    pub(crate) fn group_file_endpoint(
        &self,
        addr: Addr,
        uid: &str,
        folder: bool,
    ) -> Result<(&directory::Worker, u16)> {
        self.group_session(uid)
            .filter(|session| session.addr() == addr)
            .ok_or(Error::Offline)?
            .file_endpoint(folder)
    }
    pub(super) fn transfer_endpoint(
        &self,
        item: &Transfer,
        device: &str,
    ) -> Result<(&directory::Worker, u16)> {
        if let Some((room, member)) = self.groups.files.get(&item.uid) {
            if member != device {
                return Err(Error::Identity);
            }
            let session = self.share_session(room, member)?;
            if session.addr() != item.addr {
                return Err(Error::Identity);
            }
            session.file_endpoint(item.folder)
        } else {
            self.native_endpoint(item.addr, device, item.folder)
        }
    }
}
