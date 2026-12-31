//! Persisted preferences. Adapter discovery and connection planning live in the engine.
use serde::{Deserialize, Serialize};
use std::net::Ipv4Addr;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(rename = "NetworkPrefs"))]
#[serde(rename_all = "camelCase", default)]
pub struct Preferences {
    pub native_only: bool,
    pub nwt: bool,
    pub department: String,
    pub adapter: String,
    pub manual: Vec<Ipv4Addr>,
    /// Other /24 networks, by network address, found by a scan. Discovery
    /// announces to every host in them, as 内网通 does after its scan.
    pub subnets: Vec<Ipv4Addr>,
    pub broadcast: bool,
    pub auto_connect: bool,
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            nwt: true,
            native_only: false,
            department: String::new(),
            adapter: String::new(),
            manual: Vec::new(),
            subnets: Vec::new(),
            broadcast: true,
            // Discover on launch; the connect page is for after a disconnect.
            auto_connect: true,
        }
    }
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct TransferLimits {
    pub parallel: u8,
    pub upload_kib: u32,
    pub download_kib: u32,
    /// 「允许对方主动发送」: advertise `ACTIVE_SEND` and take files a 内网通
    /// sender pushes (1010/1014 OP 2) into the receive directory. On by
    /// default, as in 内网通.
    #[serde(default = "allow")]
    pub active_send: bool,
}

fn allow() -> bool {
    true
}

impl Default for TransferLimits {
    fn default() -> Self {
        Self {
            parallel: 3,
            upload_kib: 0,
            download_kib: 0,
            active_send: true,
        }
    }
}

impl TransferLimits {
    pub fn validate(self) -> Result<(), &'static str> {
        // Leave a slot for the opposite direction when both sides have
        // outstanding invitations. Very low rates risk remote TCP timeouts.
        if !(2..=8).contains(&self.parallel)
            || [self.upload_kib, self.download_kib]
                .iter()
                .any(|v| !matches!(v, 0 | 64..=1048576))
        {
            return Err("并发数须为 2 至 8，限速须为 0 或 64 至 1048576 KiB/s");
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::TransferLimits;

    #[test]
    fn pushes_are_allowed_by_default_and_in_older_settings() {
        assert!(TransferLimits::default().active_send);
        let old: TransferLimits =
            serde_json::from_str(r#"{"parallel":3,"uploadKib":0,"downloadKib":0}"#).unwrap();
        assert!(old.active_send);
    }
}
