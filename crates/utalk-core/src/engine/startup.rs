//! Bind endpoints before publishing a handle. Native-only sessions have no
//! IPMsg socket, but still use the configured logical address for history.
use super::{Discovery, Engine, ExpectedIdentity, Groups, Messaging, Security};
use crate::{
    Addr, Config, Error, Event, Handle, PORT, Result, check_targets, classic, network, rooms,
    secure, transfer,
};
#[cfg(test)]
use std::net::Ipv4Addr;
use std::{
    collections::HashSet,
    io,
    net::SocketAddr,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{SystemTime, UNIX_EPOCH},
};
use tokio::{
    net::{TcpListener, UdpSocket},
    sync::mpsc,
};
use utalk_protocol::{Charset, Codec, IpMsg, encodable};

/// Start listening. Call discover after the consumer is ready for events.
/// The callback should forward events immediately and never block the network task.
pub async fn start(cfg: Config, emit: impl Fn(Event) + Send + Sync + 'static) -> Result<Handle> {
    start_with(cfg, Box::new(identity()?), emit).await
}
pub async fn start_with_files(
    cfg: Config,
    emit: impl Fn(Event) + Send + Sync + 'static,
) -> Result<Handle> {
    launch(cfg, None, None, Services::Standard, emit).await
}
// Use the same machine name for the IPMsg login and host. Never substitute
// the Windows account name. A personal nickname only affects display fields.
fn machine_name() -> Option<String> {
    let name = std::env::var("COMPUTERNAME").or_else(|_| std::env::var("HOSTNAME"));
    #[cfg(target_os = "linux")]
    let name = name.or_else(|_| std::fs::read_to_string("/proc/sys/kernel/hostname"));
    // macOS exports neither variable to apps. The kernel host name carries the
    // Bonjour suffix, e.g. "Office-Mac.local"; peers expect the bare name.
    #[cfg(target_os = "macos")]
    let name = name.or_else(|_| {
        let name = rustix::system::uname()
            .nodename()
            .to_string_lossy()
            .into_owned();
        Ok::<_, std::env::VarError>(
            name.strip_suffix(".local")
                .map(str::to_owned)
                .unwrap_or(name),
        )
    });
    valid_machine_name(name.ok()?.trim()).map(str::to_owned)
}

fn valid_machine_name(name: &str) -> Option<&str> {
    (!name.is_empty()
        && name.chars().count() <= 63
        && name
            .chars()
            .all(|c| c.is_alphanumeric() || "-_.".contains(c))
        && encodable(name, Charset::Gbk))
    .then_some(name)
}

fn nickname_for(device: Option<&str>) -> String {
    device.unwrap_or("uTalk").chars().take(24).collect()
}

/// Default display name for both the desktop app and the CLI.
pub fn device_nickname() -> String {
    nickname_for(machine_name().as_deref())
}

fn identity() -> Result<IpMsg> {
    let name = machine_name();
    Ok(match name.as_deref() {
        Some(device) => IpMsg::new(device, device)?,
        None => IpMsg::new("utalk", "utalk-pc")?,
    })
}
// Windows can reserve different ranges of more than 100 ports for UDP and
// TCP. Its ephemeral TCP allocator often walks that range sequentially.
// Alternate which socket gets an OS-selected port after a collision.
async fn reserve_pair(
    bind: Addr,
    mut bind_udp: impl AsyncFnMut(SocketAddr) -> io::Result<UdpSocket>,
) -> io::Result<(UdpSocket, TcpListener)> {
    debug_assert_eq!(bind.port(), 0);
    // On Windows, several adjacent reservations can exceed 800 ports
    // in one protocol alone. Only spend the extra attempts on collisions
    // with an already bound socket, never when port 0 itself is denied.
    let mut tries = if cfg!(windows) { 2048 } else { 32 };
    let mut allocation_failures = 0;
    loop {
        let mut allocated = false;
        let attempt: io::Result<_> = async {
            if tries % 2 == 0 {
                let tcp = TcpListener::bind(bind).await?;
                allocated = true;
                let udp = bind_udp(tcp.local_addr()?).await?;
                Ok((udp, tcp))
            } else {
                let udp = bind_udp(bind.into()).await?;
                allocated = true;
                let tcp = TcpListener::bind(udp.local_addr()?).await?;
                Ok((udp, tcp))
            }
        }
        .await;
        let error = match attempt {
            Ok(pair) => return Ok(pair),
            Err(e) => e,
        };
        if !allocated {
            allocation_failures += 1;
        }
        tries -= 1;
        if tries == 0
            || allocation_failures >= 32
            || !matches!(
                error.kind(),
                io::ErrorKind::AddrInUse | io::ErrorKind::PermissionDenied
            )
        {
            return Err(error);
        }
        if tries % 32 == 0 {
            tokio::task::yield_now().await;
        }
    }
}

pub(crate) enum Services {
    Standard,
    Secure(secure::Identity, secure::Policy),
    NativeOnly(secure::Policy),
    #[cfg(test)]
    ClassicFixture,
}

// A loopback-only fixture that speaks the Classic wire format without
// advertising any uTalk extension or binding an IPMsg endpoint.
#[cfg(test)]
pub(crate) async fn start_classic_fixture(
    cfg: Config,
    book: rooms::Book,
    emit: impl Fn(Event) + Send + Sync + 'static,
) -> Result<Handle> {
    assert!(cfg.bind.ip().is_loopback() && cfg.targets.iter().all(|t| t.ip().is_loopback()));
    launch(cfg, None, Some(book), Services::ClassicFixture, emit).await
}

/// Classic discovery and direct sessions without binding or sending to IPMsg.
/// The logical port is still part of the local conversation key.
pub async fn start_native_only(
    cfg: Config,
    book: rooms::Book,
    policy: secure::Policy,
    emit: impl Fn(Event) + Send + Sync + 'static,
) -> Result<Handle> {
    if !cfg.nwt
        || !utalk_protocol::valid_id(&book.me)
        || cfg.bind.port() == 0
        || (cfg.bind.port() != PORT && !cfg.bind.ip().is_loopback())
    {
        return Err(Error::Address);
    }
    if policy.require_secure {
        return Err(Error::Room("仅加密模式不允许内网通原生连接"));
    }
    launch(cfg, None, Some(book), Services::NativeOnly(policy), emit).await
}

pub async fn start_with(
    cfg: Config,
    codec: Box<dyn Codec>,
    emit: impl Fn(Event) + Send + Sync + 'static,
) -> Result<Handle> {
    launch(cfg, Some(codec), None, Services::Standard, emit).await
}

struct BoundSockets {
    addr: Addr,
    local: HashSet<Addr>,
    socket: Option<UdpSocket>,
    reserved: Option<TcpListener>,
    subnet: Option<network::Subnet>,
}

impl BoundSockets {
    async fn bind(
        cfg: &Config,
        native_only: bool,
        reserve_files: bool,
        secure: bool,
    ) -> Result<Self> {
        let mut subnet = None;
        let (socket, reserved) = if native_only {
            (None, None)
        } else if reserve_files && cfg.bind.port() == 0 {
            let (udp, tcp) = reserve_pair(cfg.bind, UdpSocket::bind).await?;
            (Some(udp), Some(tcp))
        } else {
            let (ip, filter) = network::listen(*cfg.bind.ip());
            subnet = filter;
            let udp = UdpSocket::bind(Addr::new(ip, cfg.bind.port()))
                .await
                .map_err(|e| match e.kind() {
                    io::ErrorKind::AddrInUse | io::ErrorKind::PermissionDenied
                        if cfg.bind.port() == PORT && secure =>
                    {
                        Error::Room("无法监听 UDP 2425，请检查端口占用或使用仅内网通原生模式")
                    }
                    io::ErrorKind::AddrInUse => Error::Busy,
                    _ => Error::Io(e),
                })?;
            (Some(udp), None)
        };
        let addr = if let Some(s) = &socket {
            s.set_broadcast(true)?;
            let SocketAddr::V4(local) = s.local_addr()? else {
                return Err(Error::Address);
            };
            // A shared listener still speaks for the selected adapter only.
            if subnet.is_some() {
                Addr::new(*cfg.bind.ip(), local.port())
            } else {
                local
            }
        } else {
            cfg.bind
        };
        let mut local = HashSet::from([addr]);
        if addr.ip().is_unspecified() {
            for iface in if_addrs::get_if_addrs()? {
                if let std::net::IpAddr::V4(ip) = iface.ip() {
                    local.insert(Addr::new(ip, addr.port()));
                }
            }
        }
        Ok(Self {
            addr,
            local,
            socket,
            reserved,
            subnet,
        })
    }

    async fn configure(
        &mut self,
        supplied: Option<Box<dyn Codec>>,
        seed: Option<&rooms::Book>,
        key: Option<&secure::Identity>,
        emit: &(dyn Fn(Event) + Sync),
    ) -> Result<(Box<dyn Codec>, transfer::Pool)> {
        let mut pool = transfer::Pool::default();
        if self.socket.is_none() {
            return Ok((Box::new(identity()?), pool));
        }
        if let Some(codec) = supplied {
            return Ok((codec, pool));
        }
        let addr = self.addr;
        let codec = identity()?.with_node(seed.map(|s| s.me.clone()))?;
        let codec = if let Some(id) = key {
            codec.with_key(id.public())
        } else {
            codec
        };
        let listener = match self.reserved.take() {
            Some(l) => Ok(l),
            None => tokio::net::TcpListener::bind(addr).await,
        };
        let codec: Box<dyn Codec> = match listener {
            Ok(listener) => {
                pool.listener = Some(listener);
                Box::new(codec.enable_transfers())
            }
            Err(e)
                if key.is_some()
                    && addr.port() == PORT
                    && matches!(
                        e.kind(),
                        io::ErrorKind::PermissionDenied | io::ErrorKind::AddrInUse
                    ) =>
            {
                return Err(Error::Room(
                    "无法监听 TCP 2425，请检查端口占用或使用仅内网通原生模式",
                ));
            }
            Err(e) if key.is_some() => return Err(e.into()),
            Err(e) => {
                emit(Event::Warning {
                    detail: format!("TCP 文件端口不可用，仅支持文字。{e}"),
                });
                Box::new(codec)
            }
        };
        Ok((codec, pool))
    }
}

pub(crate) async fn launch(
    cfg: Config,
    codec: Option<Box<dyn Codec>>,
    seed: Option<rooms::Book>,
    services: Services,
    emit: impl Fn(Event) + Send + Sync + 'static,
) -> Result<Handle> {
    Config::validate_nick(&cfg.nick)?;
    check_targets(cfg.bind, &cfg.targets)?;
    let (key, policy, role) = match services {
        Services::Standard => (None, secure::Policy::default(), classic::Role::Legacy),
        Services::Secure(id, policy) => (Some(id), policy, classic::Role::GroupPeer),
        Services::NativeOnly(policy) => (None, policy, classic::Role::Standalone),
        #[cfg(test)]
        Services::ClassicFixture => (
            None,
            secure::Policy::default(),
            classic::Role::ClassicFixture,
        ),
    };
    let native_only = role.native_only();
    let mut bound = BoundSockets::bind(&cfg, native_only, codec.is_none(), key.is_some()).await?;
    let (codec, pool) = bound
        .configure(codec, seed.as_ref(), key.as_ref(), &emit)
        .await?;
    let BoundSockets {
        addr,
        socket,
        local,
        subnet,
        ..
    } = bound;
    let (tx, rx) = mpsc::channel(64);
    let sequence = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u32;
    let files = pool.listener.is_some();
    let faulty = Arc::new(AtomicBool::new(false));

    let recovery = classic::Recovery::new(seed.as_ref().map(|s| s.me.clone()), role);
    let nwt = recovery.enabled.clone();
    let profiles = recovery.active.clone();
    let mut discovery = Discovery::new(addr.port(), local, recovery);
    discovery.subnet = subnet;
    let mut engine = Engine {
        discovery,
        peers: Default::default(),
        messaging: Messaging::new(sequence),
        groups: Groups::new(seed.unwrap_or_default().reset_native()),
        security: Security::new(key, policy),
        diagnostics: Default::default(),
        faulty: faulty.clone(),
        pool,
        socket: socket.map(Arc::new),
        codec: codec.into(),
        cfg,
        emit: Box::new(emit),
    };
    engine.ensure_directory().await;
    if native_only && !profiles.load(Ordering::Relaxed) {
        return Err(Error::Room(if engine.discovery.native.is_none() {
            "无法监听 UDP 9011，请检查内网通是否占用此端口或切换网卡"
        } else {
            "内网通原生会话未就绪，请检查 UDP 9012 和文件 TCP 端口"
        }));
    }
    tokio::spawn(engine.run(rx));
    Ok(Handle {
        nwt,
        profiles,
        expected: ExpectedIdentity::default(),
        addr,
        files,
        tx,
        faulty,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn machine_names_are_safe_for_both_login_and_display() {
        for bad in ["", "a:b", "bad\nname", "🖥", &"x".repeat(64)] {
            assert_eq!(valid_machine_name(bad), None);
            assert_eq!(nickname_for(valid_machine_name(bad)), "uTalk");
        }
        for name in ["DESKTOP-09", "前台_电脑", "lab.pc"] {
            assert_eq!(nickname_for(valid_machine_name(name)), name);
        }
        let long = "电".repeat(32);
        let nick = nickname_for(valid_machine_name(&long));
        assert_eq!(nick, "电".repeat(24));
        Config::validate_nick(&nick).unwrap();
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn transient_collisions_span_multiple_windows_reservations() {
        let mut collisions = 0;
        let mut blocker = None;
        let (udp, tcp) = reserve_pair(Addr::new(Ipv4Addr::LOCALHOST, 0), async |addr| {
            if collisions < 200 {
                collisions += 1;
                if addr.port() != 0 {
                    return Err(io::ErrorKind::AddrInUse.into());
                }
                // Also prevent a successful TCP bind on UDP-first attempts.
                let udp = UdpSocket::bind(addr).await?;
                blocker = TcpListener::bind(udp.local_addr()?).await.ok();
                return Ok(udp);
            }
            UdpSocket::bind(addr).await
        })
        .await
        .unwrap();
        assert_eq!(collisions, 200);
        drop(blocker);
        assert_eq!(udp.local_addr().unwrap(), tcp.local_addr().unwrap());
    }

    #[tokio::test]
    async fn udp_can_choose_the_port_when_tcp_picks_a_udp_exclusion() {
        let mut denied = 0;
        let (udp, tcp) = reserve_pair(Addr::new(Ipv4Addr::LOCALHOST, 0), async |addr| {
            if addr.port() != 0 || denied == 1 {
                denied += 1;
                return Err(io::ErrorKind::PermissionDenied.into());
            }
            UdpSocket::bind(addr).await
        })
        .await
        .unwrap();
        assert!(denied >= 2);
        assert_eq!(udp.local_addr().unwrap(), tcp.local_addr().unwrap());
    }
}
