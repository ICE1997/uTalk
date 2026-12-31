//! Per-session credentials, trust policy and authenticated transport tasks.
use crate::{
    Addr, Body, Error, Packet, Peer, Result,
    secure::{Identity, Job, Policy},
    transfer::{reverse::Reverse, secure_reverse::Dialed},
};
use tokio::task::JoinSet;

#[derive(Default)]
pub(crate) struct Security {
    pub(crate) identity: Option<Identity>,
    pub(crate) policy: Policy,
    pub(crate) jobs: JoinSet<Job>,
    /// Pulls waiting for a uTalk sender to dial back.
    pub(crate) reverse: Reverse<Dialed>,
}

impl Security {
    pub(super) fn new(identity: Option<Identity>, policy: Policy) -> Self {
        Self {
            identity,
            policy,
            jobs: JoinSet::new(),
            reverse: Reverse::default(),
        }
    }

    pub(crate) fn rejects_plaintext(&self, addr: Addr, peer: Option<&Peer>, p: &Packet) -> bool {
        // A dial-back request carries no content: the connection it asks
        // for must present the key we already hold. See `secure_reverse`.
        !matches!(
            p.body,
            Body::Online { .. } | Body::Exit | Body::Reverse { .. }
        ) && (self.policy.require_secure
            || peer.is_some_and(|peer| peer.changed || peer.fingerprint.is_some())
            || self
                .policy
                .blocked
                .iter()
                .chain(&self.policy.trusted)
                .any(|b| b.addr == addr || (b.user == p.user && b.host == p.host)))
    }

    pub(crate) fn route(&self, p: &Peer) -> Result<Option<(Identity, String)>> {
        if p.discovery_only {
            return Err(Error::Room("当前没有 IPMsg 互通连接，请刷新联系人"));
        }
        if p.changed || self.policy.blocked(p) {
            return Err(Error::Identity);
        }
        match &p.fingerprint {
            Some(k) => Ok(Some((
                self.identity.clone().ok_or(Error::Identity)?,
                k.clone(),
            ))),
            None => Ok(None),
        }
    }
}
