//! 振屏 (X_SEND_FLASH_SCREEN, 1007): fire and forget on the ENet message
//! channel. Classic sends no receipt, so nothing is tracked or recorded.
use crate::{Addr, Client, Engine, Error, Result, nwt_codec};

impl Engine {
    pub(crate) fn send_shake(&mut self, addr: Addr, uid: &str) -> Result<()> {
        let peer = &self.peers.get(&addr).ok_or(Error::Offline)?.0;
        if !peer.native_chat || peer.client != Client::Nwt || peer.nwt_uid.as_deref() != Some(uid) {
            return Err(Error::Offline);
        }
        if peer.changed || self.security.policy.changed(peer) || self.security.policy.blocked(peer)
        {
            return Err(Error::Identity);
        }
        self.discovery
            .native
            .as_ref()
            .and_then(|n| n.service(*addr.ip(), uid))
            .ok_or(Error::Offline)?
            .send(*addr.ip(), uid, None, false, nwt_codec::shake())
    }
}

#[cfg(test)]
mod tests {
    use crate::{Addr, Error, Peer, transfer::completion_tests::engine};
    use std::net::Ipv4Addr;
    use tokio::time::Instant;

    #[tokio::test]
    async fn shake_needs_the_selected_connected_classic_device() {
        let mut engine = engine();
        let addr = Addr::new(Ipv4Addr::new(192, 0, 2, 7), 2425);
        let uid = "a".repeat(32);
        assert!(matches!(engine.send_shake(addr, &uid), Err(Error::Offline)));
        let mut peer = Peer::nwt_device(addr);
        peer.nwt_uid = Some(uid.clone());
        engine.peers.observe(peer.clone(), Instant::now());
        // Discovered but no message channel yet.
        assert!(matches!(engine.send_shake(addr, &uid), Err(Error::Offline)));
        peer.native_chat = true;
        engine.peers.observe(peer.clone(), Instant::now());
        assert!(matches!(
            engine.send_shake(addr, &"b".repeat(32)),
            Err(Error::Offline)
        ));
        // Without a live ENet session there is nowhere to send it.
        assert!(matches!(engine.send_shake(addr, &uid), Err(Error::Offline)));
        peer.changed = true;
        engine.peers.observe(peer, Instant::now());
        assert!(matches!(
            engine.send_shake(addr, &uid),
            Err(Error::Identity)
        ));
    }
}
