//! Index live group routes by member so wakeups can be scheduled by room.
//! A notification only narrows the query. SQLite and the actor independently
//! enforce the original recipients, expiry, identity and current membership.
use crate::{
    delivery::Context,
    group_jobs,
    queue::{Handoff, Queue},
    room_text,
};
use std::{
    collections::{HashMap, HashSet},
    sync::{Arc, Weak},
};
use utalk_core::{
    GroupPlan, Peer,
    rooms::{Book, Seat, State},
};
use utalk_storage::journal::Notice;

#[derive(Default)]
pub(crate) struct Recipients {
    all: bool,
    // The live map owns each route. An offline event invalidates pending
    // member-only wakeups without walking all rooms or waiting on workers.
    members: HashMap<String, Weak<Route>>,
}
impl Recipients {
    fn requested(&self) -> bool {
        self.all || !self.members.is_empty()
    }
    pub fn contains(&self, member: &str) -> bool {
        self.all
            || self
                .members
                .get(member)
                .is_some_and(|r| r.strong_count() != 0)
    }
    pub fn single(&self) -> Option<&str> {
        if !self.all && self.members.len() == 1 {
            self.members.keys().next().map(String::as_str)
        } else {
            None
        }
    }
}

#[derive(Default)]
pub(crate) struct Batch {
    files: Recipients,
    texts: Recipients,
    initial: Vec<(String, Option<GroupPlan>)>,
}

pub(crate) async fn run(ctx: Arc<Context>, key: String, batch: Batch) {
    // A concurrent manual retry may have claimed a row and be about to
    // release it. Wait before the query, or the online wakeup could miss it.
    let _room = tokio::select! {
        _ = ctx.cancelled() => None,
        guard = ctx.handoffs.lock(Handoff::Room(key.clone())) => Some(guard),
    };
    if batch.texts.requested() && !ctx.stopping() {
        room_text::scan(&ctx, &key, &batch.texts).await;
    }
    if batch.files.requested() && !ctx.stopping() {
        group_jobs::retry_online(&ctx, &key, &batch.files).await;
    }
    // Initial invitations are durable. Even at shutdown, reconcile unstarted
    // jobs so that no card stays in the transient "queued" state.
    for (card, plan) in batch.initial {
        group_jobs::initial(&ctx, &card, plan).await;
    }
}

#[derive(PartialEq, Eq)]
struct Route {
    member: String,
    addr: std::net::SocketAddrV4,
    fingerprint: Option<String>,
    classic: bool,
    file: bool,
    folder: bool,
}
impl Route {
    fn from_peer(peer: &Peer) -> Option<Self> {
        let classic = peer.classic_group_uid();
        let id = classic.or(peer.node.as_deref()).filter(|_| !peer.changed)?;
        Some(Self {
            member: id.to_owned(),
            addr: peer.addr,
            fingerprint: peer.fingerprint.clone(),
            classic: classic.is_some(),
            file: classic.is_some()
                && peer
                    .native_file_port
                    .or(peer.native_info.group_port)
                    .is_some(),
            folder: classic.is_some()
                && peer
                    .native_info
                    .folder_port
                    .or(peer.native_info.group_folder_port)
                    .is_some(),
        })
    }
}

#[derive(Default)]
pub struct Roster {
    by_member: HashMap<String, HashSet<String>>,
    members: HashMap<String, Vec<String>>,
    versions: HashMap<String, u32>,
    live: HashMap<String, Arc<Route>>,
}

impl From<&Book> for Roster {
    fn from(book: &Book) -> Self {
        let mut roster = Self::default();
        for seat in book.seats.values() {
            roster.replace(&seat.key(), seat);
        }
        roster
    }
}

impl Roster {
    fn replace(&mut self, key: &str, seat: &Seat) -> bool {
        if let Some(previous) = self.members.remove(key) {
            for member in previous {
                if let Some(rooms) = self.by_member.get_mut(&member) {
                    rooms.remove(key);
                    if rooms.is_empty() {
                        self.by_member.remove(&member);
                    }
                }
            }
        }
        if seat.state != State::Active || seat.native.as_ref().is_some_and(|n| !n.synced) {
            self.versions.remove(key);
            return false;
        }
        let mut members = vec![];
        for m in seat
            .room
            .members
            .iter()
            .filter(|m| m.joined && m.id != seat.me)
        {
            self.by_member
                .entry(m.id.clone())
                .or_default()
                .insert(key.to_owned());
            members.push(m.id.clone());
        }
        self.members.insert(key.to_owned(), members);
        true
    }

    fn online(&mut self, q: &Queue<String, Batch>, key: &str, peer: &Peer) {
        let Some(route) = Route::from_peer(peer) else {
            self.live.remove(key);
            return;
        };
        if self.live.get(key).is_some_and(|old| **old == route) {
            return;
        }
        let route = Arc::new(route);
        if let Some(keys) = self.by_member.get(&route.member) {
            for room in keys {
                q.push(room.clone(), |pending| {
                    let mut batch = pending.unwrap_or_default();
                    batch
                        .texts
                        .members
                        .insert(route.member.clone(), Arc::downgrade(&route));
                    if (route.file || route.folder) && room.starts_with("room:nwt:") {
                        batch
                            .files
                            .members
                            .insert(route.member.clone(), Arc::downgrade(&route));
                    }
                    batch
                });
            }
        }
        self.live.insert(key.to_owned(), route);
    }

    pub(crate) fn observe(&mut self, q: &Queue<String, Batch>, n: &mut Notice, stopping: bool) {
        match n {
            Notice::Message { key, message } => {
                let Some(t) = message.transfer.as_deref_mut().filter(|t| t.outgoing) else {
                    return;
                };
                let Some(link) = t.group_share.as_deref_mut().filter(|s| s.durable) else {
                    return;
                };
                // The journal has persisted the snapshot. Move the unpersisted
                // manifest out of the notice instead of cloning a whole tree.
                let plan = link.plan.take().map(|v| *v);
                q.push(key.clone(), |pending| {
                    let mut batch = pending.unwrap_or_default();
                    batch.initial.push((t.uid.clone(), plan));
                    batch
                });
            }
            _ if stopping => {}
            Notice::Online { key, peer } => self.online(q, key, peer),
            Notice::Offline { key, .. } => {
                self.live.remove(key);
            }
            Notice::Room { seat } => {
                let key = seat.key();
                if !self.replace(&key, seat) {
                    return;
                }
                let previous = self.versions.insert(key.clone(), seat.room.version);
                if previous != Some(seat.room.version) {
                    q.push(key, |pending| {
                        let mut batch = pending.unwrap_or_default();
                        batch.texts.all = true;
                        // A title or roster revision does not re-invite files.
                        batch.files.all |= previous.is_none() && seat.native.is_some();
                        batch
                    });
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Roster;
    use crate::queue::{Handoff, Queue};
    use std::collections::HashSet;
    use tokio::sync::mpsc;
    use utalk_core::rooms::{Classic, Member, Room};
    use utalk_core::{
        Peer,
        rooms::{Book, Seat, State},
    };
    use utalk_storage::journal::Notice;

    fn seat(id: &str, member: &str) -> Seat {
        let classic = Classic {
            synced: true,
            ..Default::default()
        };
        Seat {
            me: "self".into(),
            state: State::Active,
            native: Some(classic),
            room: Room {
                id: format!("nwt:{id}"),
                owner: "self".into(),
                name: id.into(),
                version: 1,
                announcement: String::new(),
                members: ["self", member]
                    .into_iter()
                    .map(|v| Member {
                        id: v.into(),
                        nick: v.into(),
                        joined: true,
                    })
                    .collect(),
            },
        }
    }

    #[tokio::test]
    async fn online_targets_only_current_rooms_and_offline_revokes_buffered_members() {
        let mut book = Book::default();
        for room in [
            seat("one", "alice"),
            seat("two", "alice"),
            seat("other", "bob"),
        ] {
            book.seats.insert(room.room.id.clone(), room);
        }
        let mut roster = Roster::from(&book);
        let (tx, mut rx) = mpsc::unbounded_channel();
        let queue = Queue::new(2, move |key, batch| {
            let tx = tx.clone();
            async move { tx.send((key, batch)).unwrap() }
        });
        let mut peer = Peer::nwt_device("127.0.0.1:2425".parse().unwrap());
        peer.nwt_uid = Some("alice".into());
        peer.native_chat = true;
        peer.native_info.groups = true;
        peer.native_file_port = Some(2222);
        let mut presence = Notice::Online {
            key: "peer".into(),
            peer,
        };
        for _ in 0..3 {
            roster.observe(&queue, &mut presence, false);
        }
        queue.idle().await;
        let mut rooms = HashSet::new();
        while let Ok((key, batch)) = rx.try_recv() {
            assert!(rooms.insert(key));
            assert!(batch.texts.contains("alice") && batch.files.contains("alice"));
            assert!(!batch.texts.contains("bob"));
        }
        assert_eq!(
            rooms,
            HashSet::from(["room:nwt:one".into(), "room:nwt:two".into()])
        );
        let mut removed = seat("one", "alice");
        removed.state = State::Removed;
        roster.observe(&queue, &mut Notice::Room { seat: removed }, false);
        let mut offline = Notice::Offline {
            key: "peer".into(),
            last_seen: None,
        };
        roster.observe(&queue, &mut offline, false);
        roster.observe(&queue, &mut presence, false);
        roster.observe(&queue, &mut offline, false);
        queue.join().await;
        let (key, batch) = rx.try_recv().unwrap();
        assert_eq!(key, "room:nwt:two");
        assert!(!batch.texts.contains("alice") && !batch.files.contains("alice"));
        assert!(rx.try_recv().is_err());
    }
    #[tokio::test]
    async fn shutdown_does_not_wait_for_a_room_busy_with_a_manual_retry() {
        use crate::{
            Delivery,
            delivery_tests::{Local, launch},
        };
        use tokio::time::{Duration, timeout};
        use utalk_core::{Config, secure::Identity};
        use utalk_storage::History;
        let tmp = tempfile::tempdir().unwrap();
        let db = History::open(&tmp.path().join("rooms.db")).await.unwrap();
        let (handle, _events) = launch(
            Config::local("sender".into()),
            Identity::generate().unwrap(),
        )
        .await;
        let delivery = Delivery::start(
            db,
            handle.clone(),
            String::new(),
            Roster::default(),
            Default::default(),
            Local,
        );
        let seat = seat("blocked", "alice");
        let held = delivery.handoffs().lock(Handoff::Room(seat.key())).await;
        delivery.observe_mut(&mut Notice::Room { seat });
        assert!(
            timeout(Duration::from_millis(15), delivery.idle())
                .await
                .is_err()
        );
        timeout(Duration::from_secs(2), delivery.shutdown())
            .await
            .unwrap();
        drop(held);
        handle.stop().await.unwrap();
    }
}
