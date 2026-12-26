//! IPv4 discovery plans, shared by manual connect and the reconnect monitor.
use crate::{Addr, Config, PORT};
use if_addrs::IfAddr;
use serde::{Deserialize, Serialize};
use std::{collections::HashSet, io, net::Ipv4Addr};

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub struct Interface {
    pub id: String,
    pub name: String,
    pub ip: Ipv4Addr,
    pub prefix: u8,
}

impl Interface {
    fn broadcast(&self) -> Option<Ipv4Addr> {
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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Preferences {
    pub adapter: String,
    pub manual: Vec<Ipv4Addr>,
    pub broadcast: bool,
    pub auto_connect: bool,
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            adapter: String::new(),
            manual: Vec::new(),
            broadcast: true,
            auto_connect: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Plan {
    pub bind: Addr,
    pub targets: Vec<Addr>,
    // Wildcard sockets must rebuild their self-address filter after DHCP changes.
    pub local: Vec<Ipv4Addr>,
}

impl Preferences {
    pub fn validate(&self, interfaces: &[Interface]) -> Result<(), String> {
        if self.adapter.len() > 512 || self.manual.len() > 32 {
            return Err("最多保存 32 个定向地址".into());
        }
        if !self.broadcast && self.manual.is_empty() {
            return Err("关闭广播前，请至少添加一个定向地址".into());
        }
        let mut seen = HashSet::new();
        for ip in &self.manual {
            if ip.octets()[0] == 0
                || ip.octets()[0] >= 224
                || ip.is_loopback()
                || interfaces
                    .iter()
                    .any(|i| i.ip == *ip || i.broadcast() == Some(*ip))
            {
                return Err(format!("{ip} 不是可用的对端 IPv4 地址"));
            }
            if !seen.insert(ip) {
                return Err(format!("地址 {ip} 已添加"));
            }
        }
        Ok(())
    }

    pub fn plan(&self, interfaces: &[Interface]) -> Result<Plan, String> {
        self.validate(interfaces)?;
        let mut local = Vec::new();
        let mut targets = Vec::new();
        let bind = if self.adapter.is_empty() {
            if interfaces.is_empty() {
                return Err("没有可用的 IPv4 网卡".into());
            }
            local.extend(interfaces.iter().map(|i| i.ip));
            if self.broadcast {
                targets.push(Addr::new(Ipv4Addr::BROADCAST, PORT));
            }
            Ipv4Addr::UNSPECIFIED
        } else {
            let iface = interfaces
                .iter()
                .filter(|i| i.id == self.adapter)
                .min_by_key(|i| (i.ip.is_link_local(), i.ip))
                .ok_or("所选网卡不可用，正在等待恢复")?;
            local.push(iface.ip);
            if self.broadcast {
                if let Some(addr) = iface.broadcast() {
                    targets.push(Addr::new(addr, PORT));
                } else if self.manual.is_empty() {
                    return Err("所选网卡没有广播地址，请添加定向地址".into());
                }
            }
            iface.ip
        };
        targets.extend(self.manual.iter().map(|ip| Addr::new(*ip, PORT)));
        Ok(Plan {
            bind: Addr::new(bind, PORT),
            targets,
            local,
        })
    }
}

impl Plan {
    pub fn config(&self, nick: String) -> Config {
        Config {
            nick,
            bind: self.bind,
            targets: self.targets.clone(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn iface(id: &str, ip: &str) -> Interface {
        Interface {
            id: id.into(),
            name: id.into(),
            ip: ip.parse().unwrap(),
            prefix: 23,
        }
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
    fn direct_only_never_adds_broadcast_and_validates_targets() {
        let interfaces = [iface("wifi", "10.0.0.1")];
        let mut prefs = Preferences {
            broadcast: false,
            ..Default::default()
        };
        assert!(!prefs.auto_connect);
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
            assert!(prefs.plan(&interfaces).is_err());
        }
        prefs.manual = vec!["10.1.0.10".parse().unwrap()];
        let plan = prefs.plan(&interfaces).unwrap();
        assert_eq!(plan.targets.len(), 1);
        assert_eq!(plan.targets[0].to_string(), "10.1.0.10:2425");
        prefs.manual.push(prefs.manual[0]);
        assert!(prefs.validate(&interfaces).is_err());
    }
}
