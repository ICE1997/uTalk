//! Which protocol reaches a peer. Every direct send and transfer decides from
//! one resolution here instead of testing peer fields ad hoc.
use crate::{Client, Error, Peer, Result, secure::Policy};

/// How a peer is reached. A fingerprint always wins: a keyed peer is never
/// sent plaintext Classic traffic, even if stale Classic capabilities remain.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Route {
    /// Plain IPMsg over UDP, files over TCP on the same port.
    IpMsg,
    /// IPMsg packets with files and folders in the authenticated channel.
    Secure { fingerprint: String },
    /// 内网通 over ENet, files and folders on the advertised TCP ports.
    Classic(Classic),
}

/// What a Classic peer has advertised. Each use checks the capability it
/// needs: a UID without a chat session cannot carry text.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Classic {
    pub uid: Option<String>,
    /// The peer is a genuine 内网通 client, not an IPMsg introduction.
    pub native: bool,
    pub chat: bool,
    pub file_port: Option<u16>,
    pub folder_port: Option<u16>,
}

impl Classic {
    /// The device UID for a chat message. A chat without one is offline.
    pub fn chat_uid(&self) -> Option<Result<&str>> {
        self.chat.then(|| self.uid.as_deref().ok_or(Error::Offline))
    }
    /// The device UID for a file offer, when the peer has a file endpoint.
    pub fn file_uid(&self) -> Option<Result<&str>> {
        self.file_port
            .map(|_| self.uid.as_deref().ok_or(Error::Offline))
    }
    /// The TCP endpoint of a direct transfer to `uid`.
    pub fn endpoint(&self, uid: &str, folder: bool) -> Result<u16> {
        if !self.native || self.uid.as_deref() != Some(uid) {
            return Err(Error::Offline);
        }
        if folder {
            self.folder_port
        } else {
            self.file_port
        }
        .ok_or(Error::Offline)
    }
}

impl Route {
    /// Resolve from the peer alone, as the caller last saw it.
    pub fn of(peer: &Peer) -> Self {
        if let Some(fingerprint) = &peer.fingerprint {
            return Self::Secure {
                fingerprint: fingerprint.clone(),
            };
        }
        let classic = Classic {
            uid: peer.nwt_uid.clone(),
            native: peer.client == Client::Nwt,
            chat: peer.native_chat,
            file_port: peer.native_file_port,
            folder_port: peer.native_info.folder_port,
        };
        if classic.uid.is_some()
            || classic.chat
            || classic.file_port.is_some()
            || classic.folder_port.is_some()
        {
            Self::Classic(classic)
        } else {
            Self::IpMsg
        }
    }

    /// Resolve under the local trust policy. A changed identity, a blocked
    /// device, or an unkeyed peer under `require_secure` has no route.
    pub fn checked(peer: &Peer, policy: &Policy) -> Result<Self> {
        // `blocked` also covers `require_secure` for unkeyed peers.
        if peer.changed || policy.blocked(peer) || policy.changed(peer) {
            return Err(Error::Identity);
        }
        Ok(Self::of(peer))
    }

    pub fn classic(&self) -> Option<&Classic> {
        match self {
            Self::Classic(c) => Some(c),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Addr, Client};
    use std::net::Ipv4Addr;

    const UID: &str = "0123456789abcdef0123456789abcdef";

    fn ipmsg() -> Peer {
        let mut p = Peer::nwt_device(Addr::new(Ipv4Addr::new(10, 0, 0, 2), 2425));
        p.client = Client::IpMsg;
        p.discovery_only = false;
        p.user = "u".into();
        p.host = "h".into();
        p
    }
    fn classic(chat: bool, file: Option<u16>, folder: Option<u16>) -> Peer {
        let mut p = Peer::nwt_device(Addr::new(Ipv4Addr::new(10, 0, 0, 3), 2425));
        p.nwt_uid = Some(UID.into());
        p.native_profile = true;
        p.native_chat = chat;
        p.native_file_port = file;
        p.native_info.folder_port = folder;
        p
    }
    fn keyed(mut p: Peer) -> Peer {
        p.fingerprint = Some("key".into());
        p
    }
    fn secure() -> Route {
        Route::Secure {
            fingerprint: "key".into(),
        }
    }
    fn route(uid: Option<&str>, chat: bool, file: Option<u16>, folder: Option<u16>) -> Route {
        Route::Classic(Classic {
            uid: uid.map(Into::into),
            native: true,
            chat,
            file_port: file,
            folder_port: folder,
        })
    }

    #[test]
    fn resolution_table() {
        let mut no_uid = classic(true, Some(6000), None);
        no_uid.nwt_uid = None;
        let mut introduced = ipmsg();
        introduced.nwt_uid = Some(UID.into());
        let cases = [
            ("plain IPMsg", ipmsg(), Route::IpMsg),
            ("keyed uTalk", keyed(ipmsg()), secure()),
            (
                "Classic chat and files",
                classic(true, Some(6000), Some(6001)),
                route(Some(UID), true, Some(6000), Some(6001)),
            ),
            (
                "Classic chat off",
                classic(false, Some(6000), None),
                route(Some(UID), false, Some(6000), None),
            ),
            (
                "Classic without ports",
                classic(true, None, None),
                route(Some(UID), true, None, None),
            ),
            (
                "Classic discovery only",
                classic(false, None, None),
                route(Some(UID), false, None, None),
            ),
            (
                "chat without UID",
                no_uid,
                route(None, true, Some(6000), None),
            ),
            (
                "IPMsg introduction with a UID",
                introduced,
                Route::Classic(Classic {
                    uid: Some(UID.into()),
                    ..Default::default()
                }),
            ),
            // Stale Classic capabilities never downgrade a keyed peer.
            (
                "keyed peer with Classic capabilities",
                keyed(classic(true, Some(6000), Some(6001))),
                secure(),
            ),
        ];
        for (name, peer, expected) in cases {
            assert_eq!(Route::of(&peer), expected, "{name}");
        }
    }

    #[test]
    fn policy_table() {
        let mut changed = classic(true, Some(6000), None);
        changed.changed = true;
        let strict = Policy {
            require_secure: true,
            ..Default::default()
        };
        let blocking = Policy {
            blocked: vec![classic(false, None, None)],
            ..Default::default()
        };
        let mut trusted_key = keyed(ipmsg());
        trusted_key.fingerprint = Some("old".into());
        let trusting = Policy {
            trusted: vec![trusted_key],
            ..Default::default()
        };
        let open = Policy::default();
        let cases: [(&str, Peer, &Policy, Result<Route>); 8] = [
            (
                "open Classic",
                classic(true, Some(6000), None),
                &open,
                Ok(route(Some(UID), true, Some(6000), None)),
            ),
            ("changed identity", changed, &open, Err(Error::Identity)),
            (
                "require_secure, unkeyed Classic",
                classic(true, Some(6000), None),
                &strict,
                Err(Error::Identity),
            ),
            (
                "require_secure, plain IPMsg",
                ipmsg(),
                &strict,
                Err(Error::Identity),
            ),
            (
                "require_secure, keyed",
                keyed(ipmsg()),
                &strict,
                Ok(secure()),
            ),
            (
                "blocked Classic UID",
                classic(true, Some(6000), None),
                &blocking,
                Err(Error::Identity),
            ),
            (
                "trusted device with another key",
                keyed(ipmsg()),
                &trusting,
                Err(Error::Identity),
            ),
            ("unrelated block list", ipmsg(), &blocking, Ok(Route::IpMsg)),
        ];
        for (name, peer, policy, expected) in cases {
            let got = Route::checked(&peer, policy);
            match (&got, &expected) {
                (Ok(a), Ok(b)) => assert_eq!(a, b, "{name}"),
                (Err(Error::Identity), Err(Error::Identity)) => {}
                _ => panic!("{name}: {got:?}"),
            }
        }
    }

    #[test]
    fn capability_table() {
        let full = route(Some(UID), true, Some(6000), Some(6001));
        let c = full.classic().unwrap();
        assert_eq!(c.chat_uid().unwrap().unwrap(), UID);
        assert_eq!(c.file_uid().unwrap().unwrap(), UID);
        assert_eq!(c.endpoint(UID, false).unwrap(), 6000);
        assert_eq!(c.endpoint(UID, true).unwrap(), 6001);
        assert!(matches!(c.endpoint("other", false), Err(Error::Offline)));

        let silent = route(Some(UID), false, None, None);
        let c = silent.classic().unwrap();
        assert!(c.chat_uid().is_none() && c.file_uid().is_none());
        assert!(matches!(c.endpoint(UID, false), Err(Error::Offline)));
        assert!(matches!(c.endpoint(UID, true), Err(Error::Offline)));

        let anonymous = route(None, true, Some(6000), None);
        let c = anonymous.classic().unwrap();
        assert!(matches!(c.chat_uid(), Some(Err(Error::Offline))));
        assert!(matches!(c.file_uid(), Some(Err(Error::Offline))));

        // An IPMsg introduction may carry a UID but no direct endpoint.
        let introduced = Classic {
            uid: Some(UID.into()),
            ..Default::default()
        };
        assert!(matches!(
            introduced.endpoint(UID, false),
            Err(Error::Offline)
        ));
        assert!(Route::IpMsg.classic().is_none() && secure().classic().is_none());
    }
}
