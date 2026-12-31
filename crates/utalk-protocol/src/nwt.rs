//! Plain public LAN presence used by ShiYeLine 3.4.3055. See the wire
//! references and limitations in docs/compatibility.md. Never use the
//! announcement as proof of identity, or connect to addresses in its body.
pub mod codec;
pub mod stream;
use std::net::Ipv4Addr;

pub const PORT: u16 = 9011;
pub const SIZE: usize = 304;
pub const TRANSPORT: u16 = 9012;
const MARKER: &[u8] = b"uTalk/1";
#[derive(Debug, Copy, Clone, Eq, PartialEq)]
pub enum Presence {
    Entry,
    Answer,
    /// Type 6: the answer to a type 5 scan probe (FUN_00658ef0).
    Found,
}

pub fn encode(
    kind: Presence,
    network: Ipv4Addr,
    device: &[u8; 32],
    session: &[u8; 16],
) -> [u8; SIZE] {
    let mut bytes = [0; SIZE];
    bytes[..4].copy_from_slice(&(SIZE as u32).to_be_bytes());
    bytes[7] = match kind {
        Presence::Entry => 1,
        Presence::Answer => 2,
        Presence::Found => 6,
    };
    bytes[11] = 1;
    bytes[12..16].copy_from_slice(&KEY);
    bytes[20..24].copy_from_slice(&network.octets());
    bytes[24..26].copy_from_slice(&PORT.to_be_bytes());
    bytes[26..28].copy_from_slice(&TRANSPORT.to_be_bytes());
    bytes[28..30].copy_from_slice(&TRANSPORT.to_be_bytes());
    bytes[30..62].copy_from_slice(device);
    bytes[95..111].copy_from_slice(session);
    bytes[160..164].copy_from_slice(&500u32.to_be_bytes());
    bytes[164..168].copy_from_slice(&0xc00700u32.to_be_bytes());
    // A uTalk endpoint is discovered by IPMsg. Don't create a second entry.
    bytes[SIZE - MARKER.len()..].copy_from_slice(MARKER);
    bytes
}

pub fn device_id(bytes: &[u8]) -> Option<String> {
    (bytes.len() == 32 && bytes != [b'0'; 32] && bytes.iter().all(u8::is_ascii_hexdigit))
        .then(|| String::from_utf8_lossy(bytes).to_ascii_lowercase())
}

pub struct Announcement {
    pub presence: Presence,
    pub uid: String,
    pub transport: u16,
}

// Keep the original suffix for older versions. Standalone instances have
// no IPMsg endpoint and can discover one another on the native transport.
const STANDALONE: &[u8] = b"NWT/uTalk/1";
pub fn mark_standalone(bytes: &mut [u8; SIZE]) {
    bytes[SIZE - STANDALONE.len()..].copy_from_slice(STANDALONE)
}

// Older clients still ignore this suffix. This is an extra transport for
// group frames, never an invitation to create a second, plaintext contact.
const GROUP_PEER: &[u8] = b"GROUP/uTalk/1";
pub fn mark_group_peer(bytes: &mut [u8; SIZE]) {
    bytes[SIZE - GROUP_PEER.len()..].copy_from_slice(GROUP_PEER)
}
pub fn parse_group_peer(bytes: &[u8]) -> Option<Announcement> {
    if !bytes.ends_with(GROUP_PEER) {
        return None;
    }
    parse_announcement(bytes).filter(|p| p.transport == TRANSPORT)
}
pub fn parse(bytes: &[u8]) -> Option<Announcement> {
    parse_for(bytes, false)
}
pub fn parse_for(bytes: &[u8], standalone: bool) -> Option<Announcement> {
    if bytes.ends_with(MARKER) && !(standalone && bytes.ends_with(STANDALONE)) {
        return None;
    }
    parse_announcement(bytes)
}
/// Default network key. 3.4.3055 writes up to ten keys, at 12 and 169..209.
const KEY: [u8; 4] = 0x5fc1d8ec_u32.to_be_bytes();
/// Largest announcement we read. 3.4.3055 receives into 16 KiB.
pub const MAX_SIZE: usize = 4096;

/// A type 5 scan probe. 3.4.3055 (FUN_005fec00) sends one to each address
/// of a private range from a temporary port, 20 at a time, and keeps the
/// /24 networks whose type 6 answers carry the default key. It records no
/// peer from either: the probe needs only a valid length, key and type.
pub fn probe(bytes: &[u8]) -> bool {
    valid(bytes) && bytes[4..8] == [0, 0, 0, 5]
}
/// The probe uTalk sends when it scans: the default key and type 5, with no
/// device or session, since a probe never makes a contact.
pub fn probe_packet() -> [u8; SIZE] {
    let mut bytes = encode(Presence::Entry, Ipv4Addr::BROADCAST, &[0; 32], &[0; 16]);
    bytes[7] = 5;
    bytes
}
/// A type 6 answer to a scan probe, from a 内网通 or uTalk on the default key.
pub fn found(bytes: &[u8]) -> bool {
    valid(bytes) && bytes[4..8] == [0, 0, 0, 6]
}
fn valid(bytes: &[u8]) -> bool {
    (SIZE..=MAX_SIZE).contains(&bytes.len())
        && bytes[..4] == (bytes.len() as u32).to_be_bytes()
        && std::iter::once(12)
            .chain((0..9).map(|k| 169 + 4 * k))
            .any(|at| bytes[at..at + 4] == KEY)
}
/// What 3.4.3055 (FUN_006585e0) checks before it records a peer: the
/// length field equals the datagram length, at least 304 bytes for an
/// entry or answer, and one of the ten key slots is a local key. It never
/// reads the constant 1 at offset 8 and replaces the UDP port at 24 by the
/// sender's source port. Older or larger variants are accepted the same way.
fn parse_announcement(bytes: &[u8]) -> Option<Announcement> {
    if !valid(bytes) || bytes[62] != 0 {
        return None;
    }
    let presence = match bytes[4..8] {
        [0, 0, 0, 1] => Presence::Entry,
        [0, 0, 0, 2] => Presence::Answer,
        _ => return None,
    };
    Some(Announcement {
        presence,
        uid: device_id(&bytes[30..62])?,
        transport: u16::from_be_bytes([bytes[26], bytes[27]]),
    })
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_scan_probe_is_recognised_and_answered_with_type_6() {
        let mut probe = encode(
            Presence::Entry,
            Ipv4Addr::BROADCAST,
            &[b'c'; 32],
            &[b'1'; 16],
        );
        probe[7] = 5;
        assert!(super::probe(&probe));
        // No device is needed, and a probe is never a contact.
        probe[30..62].fill(0);
        assert!(super::probe(&probe));
        assert!(parse(&probe).is_none());
        let mut bad = probe;
        bad[12..16].fill(0);
        assert!(!super::probe(&bad));
        assert!(!super::probe(&probe[..SIZE - 1]));
        let found = encode(
            Presence::Found,
            Ipv4Addr::BROADCAST,
            &[b'c'; 32],
            &[b'1'; 16],
        );
        assert_eq!(found[4..8], [0, 0, 0, 6]);
        assert!(!super::probe(&found) && parse(&found).is_none());
        assert!(super::found(&found) && !super::found(&probe));
        let ours = probe_packet();
        assert!(super::probe(&ours) && parse(&ours).is_none());
        assert!(!super::found(&ours));
    }
    #[test]
    fn group_transport_does_not_advertise_a_standalone_contact() {
        let mut data = encode(
            Presence::Answer,
            Ipv4Addr::BROADCAST,
            &[b'c'; 32],
            &[b'1'; 16],
        );
        assert!(parse_group_peer(&data).is_none());
        mark_standalone(&mut data);
        assert!(parse_group_peer(&data).is_none());
        mark_group_peer(&mut data);
        assert!(data.ends_with(MARKER));
        assert!(parse(&data).is_none());
        assert!(parse_for(&data, true).is_none());
        assert_eq!(parse_group_peer(&data).unwrap().uid, "c".repeat(32));
        assert!(parse_group_peer(&data[1..]).is_none());
        for offset in [7, 13, 26, 42] {
            let mut invalid = data;
            invalid[offset] = 0xff;
            assert!(parse_group_peer(&invalid).is_none());
        }
    }
    #[test]
    fn presence_has_bounded_fields_and_ignores_our_companion_advertisement() {
        let mut data = encode(
            Presence::Entry,
            Ipv4Addr::BROADCAST,
            &[b'a'; 32],
            &[b'f'; 16],
        );
        assert_eq!(&data[94..95], &[0]);
        assert_eq!(&data[95..111], &[b'f'; 16]);
        assert_eq!(&data[164..168], &[0, 0xc0, 7, 0]);
        assert_eq!(&data[..12], &[0, 0, 1, 48, 0, 0, 0, 1, 0, 0, 0, 1]);
        assert!(parse(&data).is_none());
        assert!(parse_for(&data, true).is_none());
        mark_standalone(&mut data);
        assert!(parse(&data).is_none());
        assert!(parse_for(&data, true).is_some());
        data[280..].fill(0);
        assert_eq!(parse(&data).map(|p| p.presence), Some(Presence::Entry));
        data[7] = 2;
        assert_eq!(parse(&data).map(|p| p.presence), Some(Presence::Answer));
        for n in 0..SIZE {
            assert!(parse(&data[..n]).is_none());
        }
        data[7] = 9;
        assert!(parse(&data).is_none());
        data[7] = 1;
        for pos in [13, 35, 62] {
            let mut bad = data;
            bad[pos] = 0xfe;
            assert!(parse(&bad).is_none());
        }
        data[30..62].fill(b'0');
        assert!(parse(&data).is_none());
    }

    #[test]
    fn older_and_larger_announcements_follow_classic_checks() {
        let classic = |kind| {
            let mut data = encode(kind, Ipv4Addr::BROADCAST, &[b'd'; 32], &[b'2'; 16]);
            data[SIZE - MARKER.len()..].fill(0);
            data
        };
        let mut data = classic(Presence::Answer);
        // 3.4.3055 never reads the constant at offset 8 or the UDP port at 24.
        data[8..12].copy_from_slice(&0u32.to_be_bytes());
        data[24..26].copy_from_slice(&2425u16.to_be_bytes());
        let p = parse(&data).unwrap();
        assert_eq!((p.presence, p.transport), (Presence::Answer, TRANSPORT));
        // A custom first key passes when a later slot holds the default key.
        data[12..16].copy_from_slice(&[1, 2, 3, 4]);
        assert!(parse(&data).is_none());
        data[169 + 4 * 8..169 + 4 * 9].copy_from_slice(&KEY);
        assert_eq!(parse(&data).unwrap().uid, "d".repeat(32));
        // A longer datagram is accepted when its length field matches.
        let mut long = classic(Presence::Entry).to_vec();
        long.resize(SIZE + 40, 0);
        assert!(parse(&long).is_none());
        long[..4].copy_from_slice(&((SIZE + 40) as u32).to_be_bytes());
        assert_eq!(parse(&long).unwrap().presence, Presence::Entry);
        long.truncate(SIZE + 39);
        assert!(parse(&long).is_none());
        // Shorter variants still lack the fields an entry needs.
        let mut short = classic(Presence::Entry)[..264].to_vec();
        short[..4].copy_from_slice(&264u32.to_be_bytes());
        assert!(parse(&short).is_none());
        // Our own marker still hides uTalk endpoints in every form.
        long.extend_from_slice(MARKER);
        let len = long.len() as u32;
        long[..4].copy_from_slice(&len.to_be_bytes());
        assert!(parse(&long).is_none());
        assert!(parse_announcement(&long).is_some());
    }
}
