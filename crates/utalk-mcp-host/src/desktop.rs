//! What the host needs from the desktop application around it.
use std::{future::Future, io, pin::Pin};
use utalk_storage::journal::Notice;
use zeroize::Zeroizing;

pub type Pending = Pin<Box<dyn Future<Output = ()> + Send>>;

/// UI notifications for changes the host makes on behalf of MCP clients.
pub trait Desktop: Send + Sync + 'static {
    /// A wire retry produced the same journal update a desktop retry would.
    fn notice(&self, notice: &Notice);
    /// The outgoing queue of a thread changed.
    fn outbox_changed(&self, key: &str);
    /// A queued text changed: refresh the thread and wake its delivery.
    fn queue_changed(&self, key: &str) -> Pending;
    /// The list of MCP send records changed.
    fn sends_changed(&self);
    /// Pending local actions changed.
    fn reminders_changed(&self);
}

/// Per-user protection of the grant registry, bound to a purpose.
pub trait Seal: Send + Sync + 'static {
    fn seal(&self, data: &[u8], purpose: &[u8]) -> io::Result<Zeroizing<Vec<u8>>>;
    fn open(&self, data: &[u8], purpose: &[u8]) -> io::Result<Zeroizing<Vec<u8>>>;
}

/// Tests must never touch the user's DPAPI or Keychain.
#[cfg(test)]
pub(crate) struct TestSeal;

#[cfg(test)]
impl Seal for TestSeal {
    fn seal(&self, data: &[u8], purpose: &[u8]) -> io::Result<Zeroizing<Vec<u8>>> {
        let mut out = Zeroizing::new(purpose.to_vec());
        out.push(0);
        out.extend(data.iter().map(|b| b ^ 0x5a));
        Ok(out)
    }

    fn open(&self, data: &[u8], purpose: &[u8]) -> io::Result<Zeroizing<Vec<u8>>> {
        let body = data
            .strip_prefix(purpose)
            .and_then(|rest| rest.strip_prefix(&[0]))
            .ok_or_else(|| io::Error::other("wrong purpose"))?;
        Ok(Zeroizing::new(body.iter().map(|b| b ^ 0x5a).collect()))
    }
}
