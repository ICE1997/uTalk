use super::{Discovery, Observation, Role};
use crate::{Addr, Client, PORT, Peer};
use std::{net::Ipv4Addr, time::Duration};
use tokio::time::Instant;

#[test]
fn companion_transport_is_bound_to_both_installation_and_fingerprint() {
    let uid = "a".repeat(32);
    let mut peer = Peer::nwt_device(Addr::new(Ipv4Addr::LOCALHOST, PORT));
    peer.client = Client::IpMsg;
    peer.discovery_only = false;
    peer.node = Some(uid.clone());
    peer.fingerprint = Some("1".repeat(64));
    let seen = Observation {
        transport: true,
        uid: uid.clone(),
        companion_key: peer.fingerprint.clone(),
        when: Instant::now(),
        probed: None,
    };
    assert!(seen.matches(&peer));
    assert_eq!(peer.classic_group_uid(), None);
    peer.native_info.groups = true;
    assert_eq!(peer.classic_group_uid(), Some(uid.as_str()));
    peer.changed = true;
    assert!(!seen.matches(&peer));
    assert_eq!(peer.classic_group_uid(), None);
    peer.changed = false;
    peer.node = Some("b".repeat(32));
    assert!(!seen.matches(&peer));
    peer.node = Some(uid.clone());
    peer.fingerprint = Some("2".repeat(64));
    assert!(!seen.matches(&peer));
    peer.fingerprint = None;
    assert!(!seen.matches(&peer));
    assert_eq!(peer.classic_group_uid(), None);

    let mut classic = Peer::nwt_device(peer.addr);
    classic.nwt_uid = Some(uid.clone());
    classic.native_info.groups = true;
    assert_eq!(classic.classic_group_uid(), None);
    classic.native_chat = true;
    assert!(!seen.matches(&classic));
    assert_eq!(classic.classic_group_uid(), Some(uid.as_str()));
    classic.fingerprint = seen.companion_key;
    assert_eq!(classic.classic_group_uid(), None);
}

#[tokio::test]
async fn silent_peers_are_rechecked_without_extending_their_lease() {
    let mut d = Discovery::bind(Ipv4Addr::LOCALHOST, 0, None, Role::Standalone)
        .await
        .unwrap();
    let start = Instant::now();
    let at = |s| start + Duration::from_secs(s);
    let targets: Vec<_> = (1..=33)
        .map(|i| Addr::new(Ipv4Addr::new(192, 0, 2, i), 9011))
        .collect();
    for i in 1..=34 {
        d.seen.insert(
            Ipv4Addr::new(192, 0, 2, i),
            Observation {
                transport: true,
                companion_key: None,
                uid: i.to_string(),
                when: start,
                probed: None,
            },
        );
    }
    assert!(d.due(at(94), &targets).is_empty());
    let first = d.due(at(95), &targets);
    assert_eq!(first.len(), 32);
    let rest = d.due(at(96), &targets);
    assert_eq!(rest.len(), 1);
    assert!(!first.contains(&rest[0]));
    assert!(d.due(at(104), &targets).is_empty());
    assert!(d.due(at(105), &[]).is_empty());
    assert_eq!(d.due(at(105), &targets).len(), 32);
    assert!(d.due(at(110), &targets).is_empty());
    assert!(d.seen.is_empty());
}

#[tokio::test]
async fn directed_retry_is_bounded_and_drops_removed_or_answered_addresses() {
    let mut d = Discovery::bind(Ipv4Addr::LOCALHOST, 0, None, Role::Standalone)
        .await
        .unwrap();
    let start = Instant::now();
    let at = |s| start + Duration::from_secs(s);
    let local = Ipv4Addr::new(10, 1, 2, 1);
    let broadcast = Ipv4Addr::new(10, 1, 2, 255);
    d.networks = vec![(local, 24, broadcast)];
    let remote = Ipv4Addr::new(192, 0, 2, 1);
    let answered = Ipv4Addr::new(192, 0, 2, 2);
    let removed = Ipv4Addr::new(192, 0, 2, 3);
    let targets =
        [Ipv4Addr::BROADCAST, broadcast, remote, answered, removed].map(|ip| Addr::new(ip, PORT));
    d.schedule_directed(&targets, start);
    assert_eq!(d.directed.len(), 3);
    assert!(d.retry_directed(at(2), &targets, 32).is_empty());
    d.seen.insert(
        answered,
        Observation {
            uid: "a".repeat(32),
            companion_key: None,
            transport: true,
            when: at(2),
            probed: None,
        },
    );
    assert!(d.retry_directed(at(3), &targets[..4], 0).is_empty());
    assert_eq!(d.retry_directed(at(3), &targets[..4], 32), vec![remote]);
    for t in [9, 21] {
        assert!(d.retry_directed(at(t - 1), &targets, 32).is_empty());
        assert_eq!(d.retry_directed(at(t), &targets, 32), vec![remote]);
    }
    assert!(d.directed.is_empty());
    assert!(!d.seen.contains_key(&remote));
}

#[tokio::test]
async fn directed_peers_across_subnets_do_not_expand_to_unrelated_hosts() {
    let mut d = Discovery::bind(Ipv4Addr::LOCALHOST, 0, None, Role::Standalone)
        .await
        .unwrap();
    let broad = Ipv4Addr::new(10, 3, 255, 255);
    let narrow = Ipv4Addr::new(10, 3, 7, 255);
    let peer = Ipv4Addr::new(192, 0, 2, 64);
    d.networks = vec![
        (Ipv4Addr::new(10, 3, 6, 5), 16, broad),
        (Ipv4Addr::new(10, 3, 7, 5), 24, narrow),
    ];
    let nearby = Ipv4Addr::new(10, 3, 7, 6);
    assert_eq!(d.network(nearby), narrow);
    assert!(d.targeted(nearby, &[Addr::new(narrow, 9011)]));
    assert!(!d.targeted(nearby, &[Addr::new(broad, 9011)]));
    let targets = [Addr::new(Ipv4Addr::BROADCAST, 9011), Addr::new(peer, 9011)];
    assert!(d.targeted(peer, &targets));
    assert!(!d.targeted(Ipv4Addr::new(192, 0, 2, 65), &targets));
}

#[tokio::test]
async fn a_scan_probe_gets_one_type_6_answer_a_second_at_its_own_port() {
    let mut d = Discovery::bind(Ipv4Addr::LOCALHOST, 0, None, Role::Standalone)
        .await
        .unwrap();
    let scanner = tokio::net::UdpSocket::bind((Ipv4Addr::LOCALHOST, 0))
        .await
        .unwrap();
    let Ok(std::net::SocketAddr::V4(from)) = scanner.local_addr() else {
        panic!()
    };
    d.answer_scan(from).await;
    d.answer_scan(from).await;
    let mut buf = [0; 1024];
    let (n, _) = tokio::time::timeout(Duration::from_secs(1), scanner.recv_from(&mut buf))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(n, utalk_protocol::nwt::SIZE);
    assert_eq!(buf[4..8], [0, 0, 0, 6]);
    assert!(
        tokio::time::timeout(Duration::from_millis(200), scanner.recv_from(&mut buf))
            .await
            .is_err()
    );
}
