//! Find 内网通 and uTalk in other private networks the way 内网通 3.4.3055
//! does (FUN_005fec00): a type 5 probe to each address from a temporary
//! port, 20 every 100 ms, then 2 s for late answers. Answers are grouped by
//! /24, which discovery can then announce to.
use crate::network::slash24;
use std::{
    collections::{BTreeMap, BTreeSet},
    io,
    net::{Ipv4Addr, SocketAddrV4},
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};
use tokio::{
    net::UdpSocket,
    time::{Instant, timeout_at},
};
use utalk_protocol::nwt as wire;

const BATCH: usize = 20;
const PACE: Duration = Duration::from_millis(100);
const LINGER: Duration = Duration::from_secs(2);
/// The widest range: a /16 takes about five and a half minutes.
pub const MIN_PREFIX: u8 = 16;

/// A private IPv4 range of at most a /16, written like 192.168.0.0/16.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Range {
    base: Ipv4Addr,
    prefix: u8,
}

impl Range {
    pub fn parse(text: &str) -> Result<Self, String> {
        let text = text.trim();
        let (ip, prefix) = text.split_once('/').unwrap_or((text, "32"));
        let ip: Ipv4Addr = ip
            .trim()
            .parse()
            .map_err(|_| format!("「{text}」不是有效的网段，例如 192.168.0.0/16"))?;
        let prefix: u8 = prefix
            .trim()
            .parse()
            .ok()
            .filter(|p| (MIN_PREFIX..=32).contains(p))
            .ok_or_else(|| format!("网段前缀需在 /{MIN_PREFIX} 到 /32 之间"))?;
        let mask = u32::MAX << (32 - u32::from(prefix));
        let base = Ipv4Addr::from(u32::from(ip) & mask);
        // Private blocks are /16 or wider, so the whole range is private too.
        if !base.is_private() {
            return Err("只能扫描私有网段（10.x、172.16–31.x、192.168.x）".into());
        }
        Ok(Self { base, prefix })
    }

    /// The suggestion for an adapter address: its /16.
    pub fn around(ip: Ipv4Addr) -> Option<Self> {
        Self::parse(&format!("{ip}/{MIN_PREFIX}")).ok()
    }

    pub fn contains(&self, ip: Ipv4Addr) -> bool {
        (u32::from(ip) ^ u32::from(self.base)) >> (32 - u32::from(self.prefix)) == 0
    }

    /// Host addresses, without the .0 and .255 of each /24 in a wider range.
    pub fn hosts(&self) -> impl Iterator<Item = Ipv4Addr> + use<> {
        let first = u32::from(self.base);
        let last = first | u32::MAX.checked_shr(u32::from(self.prefix)).unwrap_or(0);
        let single = self.prefix > 24;
        (first..=last)
            .map(Ipv4Addr::from)
            .filter(move |ip| single || !matches!(ip.octets()[3], 0 | 255))
    }
}

impl std::fmt::Display for Range {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}/{}", self.base, self.prefix)
    }
}

/// A /24 network and the addresses in it that answered.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(rename = "ScanFound"))]
pub struct Found {
    pub subnet: Ipv4Addr,
    pub hosts: Vec<Ipv4Addr>,
}

/// Probe every host of `range` not excluded by `skip`. `progress` gets the
/// probes sent and the total. Setting `stop` ends early with what answered.
pub async fn scan(
    bind: Ipv4Addr,
    range: Range,
    skip: impl Fn(Ipv4Addr) -> bool,
    progress: impl FnMut(usize, usize),
    stop: &AtomicBool,
) -> io::Result<Vec<Found>> {
    let hosts: Vec<_> = range.hosts().filter(|ip| !skip(*ip)).collect();
    probe(bind, wire::PORT, &hosts, progress, stop).await
}

async fn probe(
    bind: Ipv4Addr,
    port: u16,
    hosts: &[Ipv4Addr],
    mut progress: impl FnMut(usize, usize),
    stop: &AtomicBool,
) -> io::Result<Vec<Found>> {
    let socket = UdpSocket::bind(SocketAddrV4::new(bind, 0)).await?;
    let packet = wire::probe_packet();
    let wanted: BTreeSet<_> = hosts.iter().copied().collect();
    let mut answers = BTreeMap::<Ipv4Addr, BTreeSet<Ipv4Addr>>::new();
    let mut sent = 0;
    let mut first_error = None;
    for (i, chunk) in hosts.chunks(BATCH).enumerate() {
        if stop.load(Ordering::Relaxed) {
            break;
        }
        for ip in chunk {
            // A host without a route only misses this scan.
            match socket.send_to(&packet, SocketAddrV4::new(*ip, port)).await {
                Ok(_) => sent += 1,
                Err(e) => {
                    first_error.get_or_insert(e);
                }
            }
        }
        progress((i * BATCH + chunk.len()).min(hosts.len()), hosts.len());
        listen(&socket, port, &wanted, &mut answers, Instant::now() + PACE).await;
    }
    if sent == 0
        && let Some(e) = first_error
    {
        return Err(e);
    }
    if !stop.load(Ordering::Relaxed) {
        listen(
            &socket,
            port,
            &wanted,
            &mut answers,
            Instant::now() + LINGER,
        )
        .await;
    }
    let mut found = BTreeMap::<Ipv4Addr, Vec<Ipv4Addr>>::new();
    for ip in answers.into_values().flatten() {
        found.entry(slash24(ip)).or_default().push(ip);
    }
    Ok(found
        .into_iter()
        .map(|(subnet, hosts)| Found { subnet, hosts })
        .collect())
}

async fn listen(
    socket: &UdpSocket,
    port: u16,
    wanted: &BTreeSet<Ipv4Addr>,
    answers: &mut BTreeMap<Ipv4Addr, BTreeSet<Ipv4Addr>>,
    until: Instant,
) {
    let mut buf = [0; wire::MAX_SIZE];
    loop {
        match timeout_at(until, socket.recv_from(&mut buf)).await {
            Err(_) => return,
            Ok(Ok((n, std::net::SocketAddr::V4(from))))
                if from.port() == port && wanted.contains(from.ip()) && wire::found(&buf[..n]) =>
            {
                answers
                    .entry(slash24(*from.ip()))
                    .or_default()
                    .insert(*from.ip());
            }
            // Other datagrams, and on Windows the reset an unreachable
            // port reports, are not answers.
            Ok(_) => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use utalk_protocol::nwt::{Presence, encode};

    #[test]
    fn ranges_are_private_and_at_most_a_slash_16() {
        let r = Range::parse("192.168.40.9/16").unwrap();
        assert_eq!(r.to_string(), "192.168.0.0/16");
        assert_eq!(r.hosts().count(), 256 * 254);
        assert!(r.contains("192.168.255.1".parse().unwrap()));
        assert!(!r.contains("192.169.0.1".parse().unwrap()));
        let one = Range::parse(" 10.2.3.4 ").unwrap();
        assert_eq!(
            one.hosts().collect::<Vec<_>>(),
            ["10.2.3.4".parse::<Ipv4Addr>().unwrap()]
        );
        assert_eq!(Range::parse("172.20.5.0/24").unwrap().hosts().count(), 254);
        assert_eq!(Range::parse("10.0.0.0/30").unwrap().hosts().count(), 4);
        for bad in [
            "10.0.0.0/8",
            "8.8.8.0/24",
            "192.168.1.0/33",
            "abc",
            "192.168.1.0/x",
        ] {
            assert!(Range::parse(bad).is_err(), "{bad}");
        }
        assert_eq!(
            Range::around("172.16.9.8".parse().unwrap())
                .unwrap()
                .to_string(),
            "172.16.0.0/16"
        );
        assert!(Range::around("203.0.113.5".parse().unwrap()).is_none());
    }

    async fn answering(reply: Option<[u8; wire::SIZE]>) -> (u16, tokio::task::JoinHandle<usize>) {
        let peer = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let port = peer.local_addr().unwrap().port();
        let task = tokio::spawn(async move {
            let mut buf = [0; wire::MAX_SIZE];
            let mut probes = 0;
            while let Ok(Ok((n, from))) =
                tokio::time::timeout(Duration::from_millis(500), peer.recv_from(&mut buf)).await
            {
                assert!(wire::probe(&buf[..n]));
                probes += 1;
                if let Some(reply) = reply {
                    peer.send_to(&reply, from).await.unwrap();
                }
            }
            probes
        });
        (port, task)
    }

    #[tokio::test]
    async fn type_6_answers_are_grouped_by_slash_24() {
        let found = encode(
            Presence::Found,
            Ipv4Addr::BROADCAST,
            &[b'c'; 32],
            &[b'1'; 16],
        );
        let (port, peer) = answering(Some(found)).await;
        let localhost = Ipv4Addr::LOCALHOST;
        let mut seen = Vec::new();
        let result = probe(
            localhost,
            port,
            &[localhost],
            |done, total| seen.push((done, total)),
            &AtomicBool::new(false),
        )
        .await
        .unwrap();
        assert_eq!(
            result,
            [Found {
                subnet: "127.0.0.0".parse().unwrap(),
                hosts: vec![localhost],
            }]
        );
        assert_eq!(seen, [(1, 1)]);
        assert_eq!(peer.await.unwrap(), 1);
    }

    #[tokio::test]
    async fn other_answers_and_a_stop_find_nothing() {
        // An entry beacon is not an answer to a probe.
        let entry = encode(
            Presence::Entry,
            Ipv4Addr::BROADCAST,
            &[b'c'; 32],
            &[b'1'; 16],
        );
        let (port, peer) = answering(Some(entry)).await;
        let (go, halt) = (AtomicBool::new(false), AtomicBool::new(true));
        let none = probe(
            Ipv4Addr::LOCALHOST,
            port,
            &[Ipv4Addr::LOCALHOST],
            |_, _| {},
            &go,
        );
        assert!(none.await.unwrap().is_empty());
        assert_eq!(peer.await.unwrap(), 1);
        let (port, peer) = answering(None).await;
        let stopped = probe(
            Ipv4Addr::LOCALHOST,
            port,
            &[Ipv4Addr::LOCALHOST],
            |_, _| {},
            &halt,
        );
        assert!(stopped.await.unwrap().is_empty());
        assert_eq!(peer.await.unwrap(), 0);
    }
}
