//! Typed commands for the single network task. All direct transmissions
//! carry a destination and the caller's identity expectation together.
use super::Engine;
use crate::{
    Addr, CheckedOffer, Error, Event, Folder, GroupTarget, OwnCard, Peer, Quote, Result, Transfer,
    TransferLimits, classic, diagnostics, rooms, secure, transfer,
};
use std::{ops::ControlFlow, path::PathBuf};
use tokio::sync::oneshot;
use utalk_protocol::{Client, Presence};

type Reply = oneshot::Sender<Result<()>>;
pub(crate) struct Request {
    pub(crate) action: Action,
    pub(crate) reply: Reply,
}

#[derive(Clone, Debug, Default)]
pub(crate) enum ExpectedIdentity {
    /// Low-level address-only sends resolve the current occupant.
    #[default]
    Unspecified,
    /// The user selected a known device without a fingerprint.
    Unkeyed,
    Fingerprint(String),
}

impl ExpectedIdentity {
    pub(crate) fn selected(key: Option<String>) -> Self {
        key.map_or(Self::Unkeyed, Self::Fingerprint)
    }

    fn check(&self, peer: Option<&Peer>) -> Result<()> {
        let valid = match self {
            Self::Unspecified => true,
            Self::Unkeyed => peer.is_some_and(|p| p.fingerprint.is_none()),
            Self::Fingerprint(key) => peer.is_some_and(|p| p.fingerprint.as_ref() == Some(key)),
        };
        if valid { Ok(()) } else { Err(Error::Identity) }
    }
}

pub(crate) enum TextRoute {
    Automatic,
    Login { user: String, host: String },
    Classic(String),
}

pub(crate) enum TextTracking {
    Receipt(oneshot::Sender<()>),
    BatchItem(String),
}

pub(crate) enum Direct {
    Text {
        route: TextRoute,
        text: String,
        quote: Option<Quote>,
        tracking: Option<TextTracking>,
        /// When it was queued (Unix seconds): a 内网通 shows that time.
        queued: Option<u64>,
    },
    /// 密聊: shown once, stored by neither side.
    Secret {
        device: String,
        text: String,
        receipt: oneshot::Sender<()>,
    },
    NativeRich {
        device: String,
        parts: Vec<transfer::classic::Prepared>,
        queued: Option<u64>,
    },
    Offer {
        user: String,
        host: String,
        source: Box<transfer::Source>,
    },
    OfferFolder {
        device: Option<String>,
        folder: Box<Folder>,
        uid: uuid::Uuid,
    },
    NativeOffer {
        device: String,
        source: Box<transfer::Source>,
        digest: Option<[u8; 16]>,
    },
    /// 振屏 to a 内网通 device.
    Shake { device: String },
}

pub(crate) enum Action {
    CheckMove {
        old: Addr,
        current: Addr,
        uid: String,
    },
    Profile(OwnCard),
    NativeCue(Addr, classic::cues::Local),
    Trace(bool),
    Inspect(oneshot::Sender<diagnostics::Snapshot>),
    NativeAvatar(Addr, String, oneshot::Sender<classic::AvatarSource>),
    Policy(secure::Policy),
    Space(Box<rooms::Command>),
    Discover,
    Targets {
        targets: Vec<Addr>,
        department: Option<String>,
    },
    Direct {
        to: Addr,
        expected: ExpectedIdentity,
        payload: Direct,
    },
    ReceiveImage(String, Option<String>, PathBuf, u64),
    ReceiveAgain(Box<Transfer>, PathBuf),
    Limits(TransferLimits),
    Pause {
        uid: String,
        paused: bool,
    },
    Tune {
        uid: String,
        rate_kib: Option<u32>,
        move_to_front: bool,
    },
    Destination(String, oneshot::Sender<transfer::PendingDestination>),
    Accept(transfer::Acceptance),
    Cancel(String),
    Push(String),
    PlanGroup {
        offer: Box<(rooms::Post, CheckedOffer)>,
        individual: bool,
        automatic: bool,
    },
    SendGroup(Box<(GroupTarget, CheckedOffer)>),
    GroupEndpoint {
        room: String,
        member: String,
        folder: bool,
        reply: oneshot::Sender<Addr>,
    },
    RetryGroup {
        item: Box<Transfer>,
        to_direct: bool,
    },
    Stop,
}

impl Engine {
    /// Only Stop defers its reply until the sockets and workers are gone.
    pub(super) async fn handle_request(&mut self, request: Request) -> ControlFlow<Reply> {
        let Request { action, reply } = request;
        let result = match action {
            Action::Stop => return ControlFlow::Break(reply),
            Action::CheckMove { old, current, uid } => self.check_move(old, current, &uid),
            Action::Profile(card) => self.set_card(card),
            Action::NativeCue(to, local) => self.native_cue(to, local),
            Action::NativeAvatar(addr, uid, tx) => self.avatar_source(addr, &uid).map(|source| {
                let _ = tx.send(source);
            }),
            Action::Trace(enabled) => {
                self.diagnostics.trace(enabled);
                Ok(())
            }
            Action::Inspect(tx) => {
                let _ = tx.send(self.snapshot());
                Ok(())
            }
            Action::Policy(policy) => {
                self.reset_directory();
                self.policy(policy);
                self.ensure_directory().await;
                self.announce_native().await;
                Ok(())
            }
            Action::Discover => self.refresh_discovery().await,
            Action::Targets {
                targets,
                department,
            } => self.set_discovery(targets, department).await,
            Action::Direct {
                to,
                expected,
                payload,
            } => self.send_direct(to, expected, payload).await,
            Action::Space(cmd) => self.room_command(*cmd).await,
            Action::ReceiveImage(uid, scope, dir, limit) => {
                self.auto_image(uid, scope, dir, limit).await
            }
            Action::ReceiveAgain(item, dir) => self.retry_native_image(*item, dir),
            Action::Limits(limits) => self.configure_transfers(limits),
            Action::Pause { uid, paused } => self.pause_file(&uid, paused),
            Action::Tune {
                uid,
                rate_kib,
                move_to_front,
            } => self.tune(&uid, rate_kib, move_to_front),
            Action::Destination(uid, reply) => self
                .pool
                .destination(&uid)
                .and_then(|pending| reply.send(pending).map_err(|_| Error::Closed)),
            Action::Accept(choice) => self.accept_file(choice).await,
            Action::GroupEndpoint {
                room,
                member,
                folder,
                reply,
            } => self.share_session(&room, &member).and_then(|session| {
                session.file_endpoint(folder)?;
                reply.send(session.addr()).map_err(|_| Error::Closed)
            }),
            Action::PlanGroup {
                offer,
                individual,
                automatic,
            } => self.plan_group(offer.0, offer.1, individual, automatic),
            Action::SendGroup(data) => self.send_group(data.0, data.1),
            Action::RetryGroup { item, to_direct } => self.retry_group(*item, to_direct),
            Action::Cancel(uid) => self.cancel_file(&uid).await,
            Action::Push(uid) => self.push_native(&uid),
        };
        let _ = reply.send(result);
        ControlFlow::Continue(())
    }

    async fn send_direct(
        &mut self,
        to: Addr,
        expected: ExpectedIdentity,
        payload: Direct,
    ) -> Result<()> {
        expected.check(self.peers.get(&to).map(|(peer, _)| peer))?;
        match payload {
            Direct::Text {
                route,
                text,
                quote,
                tracking,
                queued,
            } => {
                let (batch_item, receipt) = match tracking {
                    Some(TextTracking::BatchItem(uid)) => (Some(uid), None),
                    Some(TextTracking::Receipt(tx)) => (None, Some(tx)),
                    None => (None, None),
                };
                let id = match route {
                    TextRoute::Classic(uid) => {
                        self.send_native(to, &uid, text, quote, batch_item, queued)?
                    }
                    TextRoute::Automatic => self.send(to, text, None, quote, batch_item).await?,
                    TextRoute::Login { user, host } => {
                        self.send(to, text, Some((user, host)), quote, batch_item)
                            .await?
                    }
                };
                if let Some(tx) = receipt {
                    self.messaging.receipts.track(to, id, tx);
                }
                Ok(())
            }
            Direct::NativeRich {
                device,
                parts,
                queued,
            } => self.send_rich(to, device, parts, queued),
            Direct::Secret {
                device,
                text,
                receipt,
            } => self.send_secret(to, &device, text, receipt),
            Direct::Shake { device } => self.send_shake(to, &device),
            Direct::OfferFolder {
                device,
                folder,
                uid,
            } => self.offer_folder(to, device, *folder, uid).await,
            Direct::NativeOffer {
                device,
                source,
                digest,
            } => self.offer_native(to, device, *source, digest),
            Direct::Offer { user, host, source } => {
                let item = self.offer(to, user, host, *source, None).await?;
                (self.emit)(Event::Transfer { item });
                Ok(())
            }
        }
    }

    async fn set_discovery(
        &mut self,
        targets: Vec<Addr>,
        department: Option<String>,
    ) -> Result<()> {
        self.replace_targets(targets);
        self.change_department(department)?;
        // 先撤销旧目标，再唤醒仍在等待的原生握手，避免重新连接已移除的地址。
        self.refresh_discovery().await
    }

    async fn refresh_discovery(&mut self) -> Result<()> {
        if self.discovery.recovery.next.is_some() {
            self.ensure_directory().await;
        }
        self.refresh_directory();
        self.announce(self.online(Presence::Entry)).await
    }

    fn check_move(&self, old: Addr, current: Addr, uid: &str) -> Result<()> {
        let (peer, _) = self.peers.get(&current).ok_or(Error::Identity)?;
        if old.ip() == current.ip()
            || peer.client != Client::Nwt
            || !peer.native_chat
            || !peer.native_profile
            || peer.changed
            || peer.nwt_uid.as_deref() != Some(uid)
            || peer.fingerprint.is_some()
            || peer.node.is_some()
            || self.security.policy.blocked(peer)
            || self.security.policy.changed(peer)
            || self
                .peers
                .iter()
                .any(|(addr, (other, _))| *addr != current && other.nwt_uid.as_deref() == Some(uid))
        {
            return Err(Error::Identity);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::{Addr, ExpectedIdentity, Peer};
    use std::net::Ipv4Addr;

    #[test]
    fn selected_identity_never_matches_a_missing_or_replaced_device() {
        let mut peer = Peer::nwt_device(Addr::new(Ipv4Addr::LOCALHOST, 4100));
        let unkeyed = ExpectedIdentity::selected(None);
        let selected = ExpectedIdentity::selected(Some("first".to_owned()));
        assert!(ExpectedIdentity::default().check(None).is_ok());
        assert!(unkeyed.check(None).is_err());
        assert!(selected.check(None).is_err());
        assert!(unkeyed.check(Some(&peer)).is_ok());
        assert!(selected.check(Some(&peer)).is_err());
        peer.fingerprint = Some("first".to_owned());
        assert!(unkeyed.check(Some(&peer)).is_err());
        assert!(selected.check(Some(&peer)).is_ok());
        peer.fingerprint = Some("second".to_owned());
        assert!(selected.check(Some(&peer)).is_err());
    }
}
