//! Socket error classes shared by discovery, receipts and transfers. Each
//! caller decides what to retry; none of them parses error text.
use std::io;

#[cfg(target_os = "macos")]
mod os {
    pub const HOST_DOWN: i32 = 64;
    pub const NO_BUFFERS: i32 = 55;
    pub const MESSAGE_SIZE: i32 = 40;
}
#[cfg(target_os = "linux")]
mod os {
    pub const HOST_DOWN: i32 = 112;
    pub const NO_BUFFERS: i32 = 105;
    pub const MESSAGE_SIZE: i32 = 90;
}
#[cfg(not(any(target_os = "macos", target_os = "linux")))]
mod os {
    pub const HOST_DOWN: i32 = 10065; // WSAEHOSTUNREACH
    pub const NO_BUFFERS: i32 = 10055; // WSAENOBUFS
    pub const MESSAGE_SIZE: i32 = 10040; // WSAEMSGSIZE
}

/// UDP send and receive errors that concern one destination or a passing
/// network change. The socket itself still works, so callers retry or count
/// the destination as unreachable for now. Windows reports ICMP port
/// unreachable as a reset; macOS refuses sends to a LAN address that stopped
/// answering ARP (EHOSTDOWN) and to a network that went away, and runs out of
/// buffers (ENOBUFS) during Wi-Fi changes.
pub(crate) fn transient(e: &io::Error) -> bool {
    use io::ErrorKind::*;
    matches!(
        e.kind(),
        ConnectionReset
            | ConnectionRefused
            | HostUnreachable
            | NetworkUnreachable
            | NetworkDown
            | AddrNotAvailable
            | Interrupted
            | TimedOut
    ) || e
        .raw_os_error()
        .is_some_and(|code| code == os::HOST_DOWN || code == os::NO_BUFFERS)
}

/// A receive error that loses only the current datagram. Windows truncates an
/// over-length datagram and reports WSAEMSGSIZE; the socket keeps working.
pub(crate) fn datagram_dropped(e: &io::Error) -> bool {
    transient(e) || e.raw_os_error() == Some(os::MESSAGE_SIZE)
}

/// A stream that ended because the peer or the path went away, rather than
/// because of local storage or invalid data. Partial downloads stay resumable
/// and durable uploads stay retryable.
pub(crate) fn is_disconnect(e: &io::Error) -> bool {
    use io::ErrorKind::*;
    matches!(
        e.kind(),
        UnexpectedEof | ConnectionAborted | BrokenPipe | NotConnected
    ) || transient(e)
}

/// macOS refuses an app's outgoing LAN connections with EHOSTUNREACH until
/// the user allows Local Network access, while the same address answers from
/// Terminal. Elsewhere this error only means a real routing problem.
pub(crate) fn local_network_blocked(e: &io::Error) -> bool {
    cfg!(target_os = "macos") && e.kind() == io::ErrorKind::HostUnreachable
}

#[cfg(test)]
mod tests {
    use super::*;
    use io::{Error, ErrorKind};

    #[test]
    fn classes_nest_and_exclude_local_faults() {
        let host_down = Error::from_raw_os_error(os::HOST_DOWN);
        let oversized = Error::from_raw_os_error(os::MESSAGE_SIZE);
        assert!(transient(&host_down) && datagram_dropped(&host_down));
        assert!(is_disconnect(&host_down));
        assert!(!transient(&oversized) && datagram_dropped(&oversized));
        assert!(is_disconnect(&Error::from(ErrorKind::UnexpectedEof)));
        assert!(is_disconnect(&Error::from(ErrorKind::NetworkDown)));
        for local in [
            ErrorKind::PermissionDenied,
            ErrorKind::StorageFull,
            ErrorKind::InvalidData,
            ErrorKind::AddrInUse,
        ] {
            let e = Error::from(local);
            assert!(!datagram_dropped(&e) && !is_disconnect(&e), "{local:?}");
        }
    }
}
