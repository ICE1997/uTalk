//! IPv4 discovery plans, shared by manual connect and the reconnect monitor.
use crate::{Addr, Config, PORT};
use if_addrs::IfAddr;
use serde::Serialize;
use std::{collections::HashSet, io, net::Ipv4Addr};

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(rename = "Adapter"))]
pub struct Interface {
    pub id: String,
    pub name: String,
    pub ip: Ipv4Addr,
    pub prefix: u8,
}

/// Whether `ip` is in the `prefix` network around `net`. Prefix 0 is
/// every address.
fn same_network(ip: Ipv4Addr, net: Ipv4Addr, prefix: u8) -> bool {
    (u32::from(ip) ^ u32::from(net))
        .checked_shr(32 - u32::from(prefix.min(32)))
        .is_none_or(|rest| rest == 0)
}

impl Interface {
    pub fn contains(&self, ip: Ipv4Addr) -> bool {
        same_network(ip, self.ip, self.prefix)
    }

    pub(super) fn broadcast(&self) -> Option<Ipv4Addr> {
        (1..=30)
            .contains(&self.prefix)
            .then(|| Ipv4Addr::from(u32::from(self.ip) | (u32::MAX >> self.prefix)))
    }
}

pub fn interfaces() -> io::Result<Vec<Interface>> {
    let mut found = Vec::new();
    for iface in if_addrs::get_if_addrs()? {
        if !iface.is_oper_up() || iface.is_loopback() {
            continue;
        }
        let IfAddr::V4(v4) = iface.addr else { continue };
        if v4.ip.is_unspecified() {
            continue;
        }
        #[cfg(windows)]
        let id = iface.adapter_name;
        #[cfg(not(windows))]
        let id = iface.name.clone();
        found.push(Interface {
            id,
            name: iface.name,
            ip: v4.ip,
            prefix: v4.prefixlen,
        });
    }
    found.sort();
    found.dedup();
    Ok(found)
}

/// The selected adapter's subnet, for a receive socket that listens on every
/// address on its behalf.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Subnet {
    ip: Ipv4Addr,
    prefix: u8,
}

impl Subnet {
    fn contains(&self, ip: Ipv4Addr) -> bool {
        same_network(ip, self.ip, self.prefix)
    }
    /// Accept senders on the adapter's own subnet and explicit targets only.
    pub(crate) fn admits(&self, sender: Ipv4Addr, targets: &[Addr]) -> bool {
        self.contains(sender) || targets.iter().any(|t| *t.ip() == sender)
    }
}

/// Where a broadcast receive socket (IPMsg 2425, Classic discovery 9011)
/// binds for the configured address, plus the filter that keeps it on the
/// selected adapter. BSD and Linux sockets bound to a unicast address never
/// receive broadcasts, so they listen on 0.0.0.0 and filter by subnet.
/// Windows delivers broadcasts to an address-bound socket and keeps it.
pub(crate) fn listen(ip: Ipv4Addr) -> (Ipv4Addr, Option<Subnet>) {
    if cfg!(windows) || ip.is_unspecified() || ip.is_loopback() {
        return (ip, None);
    }
    match interfaces() {
        Ok(list) => listen_on(ip, &list),
        Err(_) => (ip, None),
    }
}

fn listen_on(ip: Ipv4Addr, interfaces: &[Interface]) -> (Ipv4Addr, Option<Subnet>) {
    interfaces
        .iter()
        .filter(|i| i.ip == ip)
        .max_by_key(|i| i.prefix)
        .map_or((ip, None), |i| {
            (
                Ipv4Addr::UNSPECIFIED,
                Some(Subnet {
                    ip,
                    prefix: i.prefix,
                }),
            )
        })
}

pub use utalk_domain::Preferences;

/// Each saved /24 adds 254 discovery targets.
pub const MAX_SUBNETS: usize = 8;

/// The /24 network an address belongs to.
pub fn slash24(ip: Ipv4Addr) -> Ipv4Addr {
    Ipv4Addr::from(u32::from(ip) & 0xffff_ff00)
}

/// On an adapter's own network, which discovery reaches by broadcast, or in
/// a /24 that cannot be saved as a 定向网段 for that reason.
pub fn local_network(ip: Ipv4Addr, interfaces: &[Interface]) -> bool {
    interfaces
        .iter()
        .any(|i| i.contains(ip) || slash24(i.ip) == slash24(ip))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Plan {
    pub nwt: bool,
    pub department: String,
    pub bind: Addr,
    pub targets: Vec<Addr>,
    // Rebuild subnet filters after adapter swaps or prefix changes, even at the same IP.
    pub local: Vec<(String, Ipv4Addr, u8)>,
}

pub(super) fn department(value: &str) -> Result<String, &'static str> {
    if value.is_empty() {
        return Ok(String::new());
    }
    if value.len() > 255
        || value.chars().any(char::is_control)
        || value.split('/').count() > 3
        || value
            .split('/')
            .any(|s| s.trim().is_empty() || s.chars().count() > 32)
    {
        return Err("部门最多三级，每级 1 至 32 个字符，用 / 分隔");
    }
    if !utalk_protocol::encodable(value, utalk_protocol::Charset::Gbk) {
        return Err("部门包含内网通无法显示的字符，请使用 GBK 可表示的文字");
    }
    Ok(value
        .split('/')
        .map(str::trim)
        .collect::<Vec<_>>()
        .join("/"))
}

/// Convert persisted choices into live routes using the current network.
pub trait PreferencesExt {
    fn validate(&self, interfaces: &[Interface]) -> Result<(), String>;
    fn plan(&self, interfaces: &[Interface]) -> Result<Plan, String>;
}

/// This machine's own address or adapter broadcast address.
fn own(ip: Ipv4Addr, interfaces: &[Interface]) -> bool {
    interfaces
        .iter()
        .any(|i| i.ip == ip || i.broadcast() == Some(ip))
}

/// `saving` also refuses targets on this machine's own networks. A saved
/// target can become local later (another Wi-Fi, a VPN): the plan then
/// skips it instead of taking the whole session down.
fn check(this: &Preferences, interfaces: &[Interface], saving: bool) -> Result<(), String> {
    if this.native_only && !this.nwt {
        return Err("仅内网通原生模式需要启用内网通设备发现".into());
    }
    department(&this.department)?;
    if this.adapter.len() > 512 || this.manual.len() > 32 {
        return Err("最多保存 32 个定向地址".into());
    }
    if !this.broadcast && this.manual.is_empty() && this.subnets.is_empty() {
        return Err("关闭广播前，请至少添加一个定向地址".into());
    }
    if this.subnets.len() > MAX_SUBNETS {
        return Err(format!("最多保存 {MAX_SUBNETS} 个定向网段"));
    }
    let mut nets = HashSet::new();
    for net in &this.subnets {
        if net.octets()[3] != 0 || !net.is_private() {
            return Err(format!("{net} 不是私有网段的 /24 网络地址"));
        }
        if saving && interfaces.iter().any(|i| slash24(i.ip) == *net) {
            return Err(format!("{net}/24 是本机所在网段，无需添加"));
        }
        if !nets.insert(net) {
            return Err(format!("网段 {net}/24 已添加"));
        }
    }
    let mut seen = HashSet::new();
    for ip in &this.manual {
        if ip.octets()[0] == 0
            || ip.octets()[0] >= 224
            || ip.is_loopback()
            || (saving && own(*ip, interfaces))
        {
            return Err(format!("{ip} 不是可用的对端 IPv4 地址"));
        }
        if !seen.insert(ip) {
            return Err(format!("地址 {ip} 已添加"));
        }
    }
    Ok(())
}

impl PreferencesExt for Preferences {
    fn validate(&self, interfaces: &[Interface]) -> Result<(), String> {
        check(self, interfaces, true)
    }

    fn plan(&self, interfaces: &[Interface]) -> Result<Plan, String> {
        check(self, interfaces, false)?;
        let mut local = Vec::new();
        let mut targets = Vec::new();
        let bind = if self.adapter.is_empty() {
            if interfaces.is_empty() {
                return Err("没有可用的 IPv4 网卡".into());
            }
            local.extend(interfaces.iter().map(|i| (i.id.clone(), i.ip, i.prefix)));
            local.sort_unstable();
            if self.broadcast {
                // Windows may route the limited broadcast through only one adapter.
                // Send one additional directed broadcast per distinct local subnet.
                for ip in interfaces.iter().filter_map(Interface::broadcast) {
                    let addr = Addr::new(ip, PORT);
                    if !targets.contains(&addr) {
                        targets.push(addr);
                    }
                }
                // macOS refuses the limited broadcast from an unbound socket
                // (EHOSTUNREACH). The directed broadcasts already reach every
                // local subnet, so keep it only as a fallback there.
                if !cfg!(target_os = "macos") || targets.is_empty() {
                    targets.insert(0, Addr::new(Ipv4Addr::BROADCAST, PORT));
                }
            }
            Ipv4Addr::UNSPECIFIED
        } else {
            let iface = interfaces
                .iter()
                .filter(|i| i.id == self.adapter)
                .min_by_key(|i| (i.ip.is_link_local(), i.ip))
                .ok_or("所选网卡不可用，正在等待恢复")?;
            local.push((iface.id.clone(), iface.ip, iface.prefix));
            if self.broadcast {
                if let Some(addr) = iface.broadcast() {
                    targets.push(Addr::new(addr, PORT));
                } else if self.manual.is_empty() {
                    return Err("所选网卡没有广播地址，请添加定向地址".into());
                }
            }
            iface.ip
        };
        targets.extend(
            self.manual
                .iter()
                .filter(|ip| !own(**ip, interfaces))
                .map(|ip| Addr::new(*ip, PORT)),
        );
        let mut seen: HashSet<Addr> = targets.iter().copied().collect();
        for net in &self.subnets {
            let base = u32::from(*net);
            for host in 1..=254 {
                let addr = Addr::new(Ipv4Addr::from(base + host), PORT);
                if !own(*addr.ip(), interfaces) && seen.insert(addr) {
                    targets.push(addr);
                }
            }
        }
        Ok(Plan {
            nwt: self.nwt,
            department: department(&self.department)?,
            bind: Addr::new(bind, PORT),
            targets,
            local,
        })
    }
}

impl Plan {
    pub fn config(&self, nick: String) -> Config {
        Config {
            nwt: self.nwt,
            department: self.department.clone(),
            nick,
            bind: self.bind,
            targets: self.targets.clone(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    #[ignore = "requires an active non-loopback IPv4 adapter"]
    async fn bind_system_adapters_without_discovery() {
        let list = interfaces().unwrap();
        assert!(!list.is_empty());
        let mut checked = HashSet::new();
        for item in &list {
            assert!(!item.id.is_empty());
            if !checked.insert(&item.id) {
                continue;
            }
            let prefs = Preferences {
                adapter: item.id.clone(),
                manual: vec!["192.0.2.123".parse().unwrap()],
                broadcast: false,
                auto_connect: false,
                ..Default::default()
            };
            let plan = prefs.plan(&list).unwrap();
            assert!(
                list.iter()
                    .any(|i| i.id == item.id && i.ip == *plan.bind.ip())
            );
            let mut cfg = plan.config("测试".into());
            // No discovery or exit packets are sent by this adapter check.
            cfg.targets.clear();
            cfg.bind.set_port(0);
            let node = crate::start_with_files(cfg, |_| {}).await.unwrap();
            assert_eq!(node.addr().ip(), plan.bind.ip());
            assert!(node.files_enabled());
            node.stop().await.unwrap();
        }
        println!("Bound {} unique IPv4 adapters", checked.len());
    }

    fn iface(id: &str, ip: &str) -> Interface {
        Interface {
            id: id.into(),
            name: id.into(),
            ip: ip.parse().unwrap(),
            prefix: 23,
        }
    }

    #[test]
    fn auto_includes_distinct_subnet_broadcasts_and_old_preferences_upgrade() {
        let prefs: Preferences = serde_json::from_str(
            r#"{"adapter":"","broadcast":true,"manual":[],"autoConnect":false}"#,
        )
        .unwrap();
        let plan = prefs
            .plan(&[
                iface("wired", "192.168.4.7"),
                iface("wifi", "192.168.4.9"),
                iface("virtual", "10.0.0.1"),
            ])
            .unwrap();
        assert!(plan.nwt);
        let directed = ["192.168.5.255:2425", "10.0.1.255:2425"];
        // macOS keeps the limited broadcast only as a fallback.
        let expected: Vec<_> = if cfg!(target_os = "macos") {
            directed.to_vec()
        } else {
            [&["255.255.255.255:2425"][..], &directed].concat()
        };
        assert_eq!(
            plan.targets
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>(),
            expected
        );
        assert!(
            Preferences {
                department: "总务/行政/档案".into(),
                ..Default::default()
            }
            .validate(&[])
            .is_ok()
        );
        assert!(
            Preferences {
                department: "研发😀".into(),
                ..Default::default()
            }
            .validate(&[])
            .is_err()
        );
        assert!(
            Preferences {
                department: "a//c".into(),
                ..Default::default()
            }
            .validate(&[])
            .is_err()
        );
    }

    #[test]
    fn standalone_is_opt_in_and_requires_discovery() {
        let mut old: Preferences = serde_json::from_str(r#"{"nwt":false}"#).unwrap();
        assert!(!old.native_only);
        old.native_only = true;
        assert!(old.validate(&[]).is_err());
        old.nwt = true;
        assert!(old.validate(&[]).is_ok());
        assert_eq!(serde_json::to_value(old).unwrap()["nativeOnly"], true);
    }

    #[test]
    fn fixed_adapter_tracks_dhcp_without_falling_back_to_vpn() {
        let prefs = Preferences {
            adapter: "wifi".into(),
            ..Default::default()
        };
        let vpn = iface("vpn", "10.1.2.3");
        let mut list = vec![vpn, iface("wifi", "192.168.2.15")];
        let plan = prefs.plan(&list).unwrap();
        assert_eq!(plan.bind.to_string(), "192.168.2.15:2425");
        assert_eq!(plan.targets[0].to_string(), "192.168.3.255:2425");
        assert!(prefs.plan(&list[..1]).is_err());
        list[1].ip = "192.168.3.50".parse().unwrap();
        assert_ne!(prefs.plan(&list).unwrap(), plan);
    }

    #[test]
    fn adapter_listener_shares_the_port_but_filters_to_its_subnet() {
        let list = [iface("wifi", "192.168.2.15"), iface("vpn", "10.1.2.3")];
        let ip = "192.168.2.15".parse().unwrap();
        let (bind, subnet) = listen_on(ip, &list);
        assert_eq!(bind, Ipv4Addr::UNSPECIFIED);
        let subnet = subnet.unwrap();
        let manual = [Addr::new("172.16.0.9".parse().unwrap(), PORT)];
        // The /23 covers 192.168.2.0 to 192.168.3.255, including its broadcast.
        for sender in ["192.168.2.1", "192.168.3.254", "192.168.2.15", "172.16.0.9"] {
            assert!(subnet.admits(sender.parse().unwrap(), &manual), "{sender}");
        }
        for sender in ["192.168.4.1", "10.1.2.4", "172.16.0.8"] {
            assert!(!subnet.admits(sender.parse().unwrap(), &manual), "{sender}");
        }
        // An address no adapter owns keeps its own bind, unfiltered.
        let gone = "192.168.9.9".parse().unwrap();
        assert_eq!(listen_on(gone, &list), (gone, None));
        // Automatic mode and loopback fixtures are never rewritten.
        assert_eq!(listen(Ipv4Addr::UNSPECIFIED), (Ipv4Addr::UNSPECIFIED, None));
        assert_eq!(listen(Ipv4Addr::LOCALHOST), (Ipv4Addr::LOCALHOST, None));
    }

    #[test]
    fn scanned_subnets_expand_to_their_hosts_and_stay_private() {
        let interfaces = [iface("wifi", "192.168.40.9")];
        let net = |s: &str| s.parse::<Ipv4Addr>().unwrap();
        let mut prefs = Preferences {
            broadcast: false,
            manual: vec![net("192.168.7.20")],
            subnets: vec![net("192.168.7.0"), net("10.3.4.0")],
            ..Default::default()
        };
        let plan = prefs.plan(&interfaces).unwrap();
        // The manual address is not repeated; .0 and .255 are never targets.
        assert_eq!(plan.targets.len(), 1 + 254 * 2 - 1);
        assert_eq!(plan.targets[0], Addr::new(net("192.168.7.20"), PORT));
        assert!(plan.targets.contains(&Addr::new(net("10.3.4.254"), PORT)));
        assert!(
            !plan
                .targets
                .iter()
                .any(|t| matches!(t.ip().octets()[3], 0 | 255))
        );
        // A subnet alone is enough to turn broadcast off.
        prefs.manual.clear();
        assert!(prefs.plan(&interfaces).is_ok());
        for bad in [
            vec![net("192.168.7.1")],
            vec![net("8.8.8.0")],
            vec![net("192.168.40.0")],
            vec![net("10.3.4.0"), net("10.3.4.0")],
            (0..9).map(|i| Ipv4Addr::new(10, 9, i, 0)).collect(),
        ] {
            prefs.subnets = bad;
            assert!(prefs.validate(&interfaces).is_err(), "{:?}", prefs.subnets);
        }
    }

    #[test]
    fn saved_targets_that_became_local_are_skipped_not_fatal() {
        let net = |s: &str| s.parse::<Ipv4Addr>().unwrap();
        let prefs = Preferences {
            manual: vec![net("192.168.7.20"), net("10.3.4.5")],
            subnets: vec![net("192.168.7.0")],
            ..Default::default()
        };
        let office = [iface("wifi", "192.168.40.9")];
        assert!(prefs.validate(&office).is_ok());
        // Later this machine joins 192.168.7.x as .20.
        let moved = [iface("wifi", "192.168.40.9"), iface("vpn", "192.168.7.20")];
        assert!(prefs.validate(&moved).is_err());
        let plan = prefs.plan(&moved).unwrap();
        assert!(plan.targets.contains(&Addr::new(net("10.3.4.5"), PORT)));
        assert!(plan.targets.contains(&Addr::new(net("192.168.7.21"), PORT)));
        // Never ourselves; the adapters' broadcasts are targets by design.
        assert!(
            !plan
                .targets
                .iter()
                .any(|t| moved.iter().any(|i| i.ip == *t.ip()))
        );
    }

    #[test]
    fn direct_only_never_adds_broadcast_and_validates_targets() {
        let interfaces = [iface("wifi", "10.0.0.1")];
        let mut prefs = Preferences {
            broadcast: false,
            ..Default::default()
        };
        assert!(prefs.auto_connect);
        assert!(prefs.plan(&interfaces).is_err());
        for ip in [
            "0.0.0.0",
            "127.0.0.1",
            "224.0.0.1",
            "255.255.255.255",
            "10.0.0.1",
            "10.0.1.255",
        ] {
            prefs.manual = vec![ip.parse().unwrap()];
            assert!(prefs.validate(&interfaces).is_err(), "{ip}");
        }
        // Our own address, once saved, is skipped rather than fatal.
        prefs.manual = vec!["10.0.0.1".parse().unwrap()];
        assert!(prefs.plan(&interfaces).unwrap().targets.is_empty());
        prefs.manual = vec!["10.1.0.10".parse().unwrap()];
        let plan = prefs.plan(&interfaces).unwrap();
        assert_eq!(plan.targets.len(), 1);
        assert_eq!(plan.targets[0].to_string(), "10.1.0.10:2425");
        prefs.manual.push(prefs.manual[0]);
        assert!(prefs.validate(&interfaces).is_err());
    }
}
