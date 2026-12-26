//! Plain public LAN presence used by ShiYeLine 3.4.3055. See the wire
//! references and limitations in docs/compatibility.md. Never use the
//! announcement as proof of identity, or connect to addresses in its body.
use std::net::Ipv4Addr;

pub const PORT: u16 = 9011;
pub const SIZE: usize = 304;
const TRANSPORT: u16 = 9012;
const MARKER: &[u8] = b"uTalk/1";
#[derive(Debug, Copy, Clone, Eq, PartialEq)]
pub enum Presence {
    Entry,
    Answer,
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
    };
    bytes[11] = 1;
    bytes[12..16].copy_from_slice(&0x5fc1d8ec_u32.to_be_bytes());
    bytes[20..24].copy_from_slice(&network.octets());
    bytes[24..26].copy_from_slice(&PORT.to_be_bytes());
    bytes[26..28].copy_from_slice(&TRANSPORT.to_be_bytes());
    bytes[28..30].copy_from_slice(&TRANSPORT.to_be_bytes());
    bytes[30..62].copy_from_slice(device);
    bytes[94..110].copy_from_slice(session);
    bytes[160..164].copy_from_slice(&500u32.to_be_bytes());
    // A uTalk endpoint is discovered by IPMsg. Don't create a second entry.
    bytes[SIZE - MARKER.len()..].copy_from_slice(MARKER);
    bytes
}

pub fn parse(bytes: &[u8]) -> Option<Presence> {
    if bytes.len() != SIZE
        || bytes[..4] != (SIZE as u32).to_be_bytes()
        || bytes[24..26] != PORT.to_be_bytes()
        || !bytes[30..62].iter().all(u8::is_ascii_hexdigit)
        || bytes.ends_with(MARKER)
    {
        return None;
    }
    match bytes[4..8] {
        [0, 0, 0, 1] => Some(Presence::Entry),
        [0, 0, 0, 2] => Some(Presence::Answer),
        _ => None,
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn presence_has_bounded_fields_and_ignores_our_companion_advertisement() {
        let mut data = encode(Presence::Entry, Ipv4Addr::BROADCAST, &[b'a'; 32], &[5; 16]);
        assert_eq!(&data[..12], &[0, 0, 1, 48, 0, 0, 0, 1, 0, 0, 0, 1]);
        assert_eq!(parse(&data), None);
        data[280..].fill(0);
        assert_eq!(parse(&data), Some(Presence::Entry));
        data[7] = 2;
        assert_eq!(parse(&data), Some(Presence::Answer));
        for n in 0..SIZE {
            assert_eq!(parse(&data[..n]), None)
        }
        data[7] = 9;
        assert_eq!(parse(&data), None);
        data[7] = 1;
        data[35] = 0;
        assert_eq!(parse(&data), None);
    }
}
