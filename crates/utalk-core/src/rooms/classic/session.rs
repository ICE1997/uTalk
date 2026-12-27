//! Resolve one unambiguous live endpoint for a Classic group member.
use super::current;
use crate::rooms::{Member, check};
use crate::{Addr, Engine, Error, Peer, Result, nwt_directory};
use std::collections::HashMap;

// A Classic roster has a single UID namespace. Even a peer which cannot
// currently receive a file must count when detecting duplicate claims.
fn claims(peer: &Peer) -> impl Iterator<Item = &str> {
    let classic = peer.nwt_uid.as_deref();
    let node = peer.node.as_deref().filter(|id| Some(*id) != classic);
    classic.into_iter().chain(node)
}

fn unique_claim<'a>(peers: impl Iterator<Item = &'a Peer>, uid: &str) -> Option<&'a Peer> {
    let mut matches = peers.filter(|peer| claims(peer).any(|id| id == uid));
    let peer = matches.next()?;
    matches.next().is_none().then_some(peer)
}

fn index_claims<'a>(peers: impl Iterator<Item = &'a Peer>) -> HashMap<&'a str, Option<&'a Peer>> {
    let mut by_uid = HashMap::new();
    for peer in peers {
        for uid in claims(peer) {
            by_uid
                .entry(uid)
                .and_modify(|p| *p = None)
                .or_insert(Some(peer));
        }
    }
    by_uid
}

/// A borrow of the actor's current session. Neither a group plan nor the
/// journal can retain this proof across requests.
pub(crate) struct GroupSession<'a> {
    peer: &'a Peer,
    service: &'a nwt_directory::Worker,
}

impl<'a> GroupSession<'a> {
    pub(crate) fn addr(&self) -> Addr {
        self.peer.addr
    }

    pub(crate) fn file_endpoint(&self, folder: bool) -> Result<(&'a nwt_directory::Worker, u16)> {
        let port = group_port(self.peer, folder).ok_or(Error::Offline)?;
        Ok((self.service, port))
    }
}

// Only used with a peer validated for Classic groups. A dual-protocol
// installation must never fall back to plaintext direct capabilities.
pub(super) fn group_port(peer: &Peer, folder: bool) -> Option<u16> {
    match (peer.fingerprint.is_some(), folder) {
        (true, true) => peer.native_info.group_folder_port,
        (true, false) => peer.native_info.group_port,
        (false, true) => peer.native_info.folder_port,
        (false, false) => peer.native_file_port,
    }
}

impl Engine {
    pub(crate) fn share_peer(&self, room: &str, member: &str) -> Result<Addr> {
        Ok(self.share_session(room, member)?.addr())
    }

    pub(crate) fn share_session(&self, room: &str, member: &str) -> Result<GroupSession<'_>> {
        let seat = self.groups.book.seats.get(room).ok_or(Error::Inactive)?;
        check(current(seat) && seat.room.joined(member))?;
        self.group_session(member).ok_or(Error::Offline)
    }

    // Preflight is the only operation that needs every joined recipient.
    // Index claims once for this pass, then check the same live session and
    // policy gates used by each subsequent, independent send.
    pub(crate) fn group_recipients(
        &self,
        room: &str,
    ) -> Result<impl Iterator<Item = (&Member, Option<GroupSession<'_>>)>> {
        let seat = self.groups.book.seats.get(room).ok_or(Error::Inactive)?;
        check(current(seat))?;
        let index = index_claims(self.peers.values().map(|(peer, _)| peer));
        Ok(seat
            .room
            .members
            .iter()
            .filter(|member| member.joined && member.id != seat.me)
            .map(move |member| {
                let session = index
                    .get(member.id.as_str())
                    .copied()
                    .flatten()
                    .and_then(|peer| self.live_group_session(&member.id, peer));
                (member, session)
            }))
    }

    pub(crate) fn group_peer(&self, uid: &str) -> Option<&Peer> {
        self.group_session(uid).map(|session| session.peer)
    }

    pub(crate) fn group_session(&self, uid: &str) -> Option<GroupSession<'_>> {
        let peer = unique_claim(self.peers.values().map(|(peer, _)| peer), uid)?;
        self.live_group_session(uid, peer)
    }

    fn live_group_session<'a>(&'a self, uid: &str, peer: &'a Peer) -> Option<GroupSession<'a>> {
        if self.security.policy.require_secure
            || uid == self.groups.book.me
            || peer.classic_group_uid() != Some(uid)
            || peer.changed
            || self.security.policy.blocked(peer)
            || self.security.policy.changed(peer)
        {
            return None;
        }
        let service = self
            .discovery
            .native
            .as_ref()?
            .service(*peer.addr.ip(), uid)?;
        Some(GroupSession { peer, service })
    }

    pub(super) fn group_send(&self, uid: &str, data: Vec<u8>) -> Result<Addr> {
        let session = self.group_session(uid).ok_or(Error::Offline)?;
        session
            .service
            .send(*session.addr().ip(), uid, None, false, data)?;
        Ok(session.addr())
    }
}

#[cfg(test)]
mod tests {
    use super::{group_port, index_claims, unique_claim};
    use crate::{Addr, Peer};
    use std::net::Ipv4Addr;

    #[test]
    fn preflight_and_dispatch_reject_ambiguous_uids_across_protocols() {
        let mut first = Peer::nwt_device(Addr::new(Ipv4Addr::LOCALHOST, 4100));
        first.nwt_uid = Some("shared".into());
        first.node = first.nwt_uid.clone();
        let mut other = Peer::nwt_device(Addr::new(Ipv4Addr::LOCALHOST, 4101));
        other.node = Some("shared".into());
        other.nwt_uid = Some("other".into());
        other.changed = true;
        let preflight = index_claims([&first].into_iter());
        assert_eq!(preflight["shared"], Some(&first));
        // An additional claim after planning invalidates the selected
        // recipient even if that other device is not itself eligible.
        let peers = [&first, &other];
        assert!(unique_claim(peers.into_iter(), "shared").is_none());
        let next = index_claims(peers.into_iter());
        assert!(next["shared"].is_none());
        assert_eq!(next["other"], Some(&other));
        assert_eq!(unique_claim([&first].into_iter(), "shared"), Some(&first));
        assert!(unique_claim(peers.into_iter(), "missing").is_none());
    }

    #[test]
    fn dual_protocol_group_files_never_use_direct_ports() {
        let mut peer = Peer::nwt_device(Addr::new(Ipv4Addr::LOCALHOST, 4100));
        peer.native_file_port = Some(6001);
        peer.native_info.folder_port = Some(6002);
        assert_eq!(group_port(&peer, false), Some(6001));
        assert_eq!(group_port(&peer, true), Some(6002));
        peer.fingerprint = Some("key".into());
        assert_eq!(group_port(&peer, false), None);
        assert_eq!(group_port(&peer, true), None);
        peer.native_info.group_port = Some(7001);
        peer.native_info.group_folder_port = Some(7002);
        assert_eq!(group_port(&peer, false), Some(7001));
        assert_eq!(group_port(&peer, true), Some(7002));
    }
}
