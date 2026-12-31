use clap::{ArgGroup, Parser};
use std::{net::SocketAddrV4, path::PathBuf, process::ExitCode, time::Duration};
use tokio::{sync::mpsc, time::sleep};
use utalk_core::{Config, Event, Handle, Peer, Stage};
use utalk_service::routing::DirectText;

#[derive(Parser, Debug)]
#[command(version, about = "uTalk IPMsg 文字和附件互通验证工具（默认明文）",group(ArgGroup::new("mode").args(["probe","send","file","folder","image","receive_dir","reject_file"])))]
struct Options {
    /// 使用临时身份，仅接受加密通信，供隔离环境下的双端测试使用
    #[arg(long, requires = "peer")]
    secure_test: bool,
    /// 本机监听地址
    #[arg(long, default_value = "0.0.0.0:2425")]
    bind: SocketAddrV4,
    /// 只向指定的 IPv4:端口 发送上线和下线通知。省略时广播
    #[arg(long)]
    peer: Option<SocketAddrV4>,
    /// 显示昵称，默认使用本机设备名称
    #[arg(long)]
    name: Option<String>,
    /// 在限时内验证发现，成功则退出
    #[arg(long)]
    probe: bool,
    /// 只向响应发现的指定 peer 发送一条消息，收到协议回执后退出
    #[arg(long, requires = "peer")]
    send: Option<String>,
    /// 向指定对端发送一个普通文件，等待对端下载
    #[arg(long, requires = "peer")]
    file: Option<PathBuf>,
    /// 发送文件夹，仅用于两端均启用 --secure-test 的隔离验证
    #[arg(long, requires_all=["peer","secure_test"])]
    folder: Option<PathBuf>,
    /// 向指定对端发送 PNG，未声明图片能力时按文件发送
    #[arg(long, requires = "peer")]
    image: Option<PathBuf>,
    /// 自动接收指定对端的第一个非空附件到此目录，仅用于可信的测试环境
    #[arg(long, requires = "peer")]
    receive_dir: Option<PathBuf>,
    /// 拒绝指定对端的首个文件邀请，验证拒绝通知
    #[arg(long, requires = "peer")]
    reject_file: bool,
    /// 单次验证超时秒数（默认文字 6 秒、附件 120 秒）
    #[arg(long,value_parser=clap::value_parser!(u64).range(1..=600))]
    wait: Option<u64>,
}

impl Options {
    fn files(&self) -> bool {
        self.file.is_some()
            || self.folder.is_some()
            || self.image.is_some()
            || self.receive_dir.is_some()
            || self.reject_file
    }
}
fn report(event: &Event) {
    match event {
        Event::Online {
            peer:
                Peer {
                    addr,
                    nick,
                    client,
                    charset,
                    ..
                },
        } => println!("ONLINE {addr} {client:?} {charset:?} {nick:?}"),
        Event::Space(_) => {}
        Event::Offline { addr, .. } => println!("OFFLINE {addr}"),
        Event::Reply {
            addr,
            id,
            text,
            quote,
            ..
        } => println!("REPLY {addr} #{id} {:?}", quote.plain(text)),
        Event::Incoming { addr, id, text, .. } => println!("IN {addr} #{id} {text:?}"),
        Event::Replayed {
            addr, id, text, at, ..
        } => println!("IN {addr} #{id} {text:?} (offline, {at})"),
        Event::Secret { addr, text } => println!("SECRET {addr} {text:?}"),
        Event::Outgoing { addr, id, .. } => println!("OUT {addr} #{id}"),
        Event::Delivered { addr, id } => println!("ACK {addr} #{id}"),
        Event::Timeout { addr, id } => println!("TIMEOUT {addr} #{id}"),
        Event::Transfer { item } => println!("FILE {} {:?}", item.uid, item.stage),
        Event::Warning { detail } => eprintln!("WARN {detail}"),
        Event::Resolved { detail } => eprintln!("RESOLVED {detail}"),
        Event::Shake { addr } => println!("SHAKE {addr}"),
        Event::Typing { addr } => println!("TYPING {addr}"),
    }
}

// In file mode only act on the selected peer's first transfer in the
// requested direction. A UDP acknowledgement isn't a completed download.
async fn transfer(
    opts: Options,
    node: &Handle,
    mut events: mpsc::UnboundedReceiver<Event>,
) -> Result<(), String> {
    let addr = opts.peer.ok_or("文件验证需要 --peer")?;
    let mut receive = opts.receive_dir;
    let mut chosen = None;
    let image = opts.image.is_some();
    if let Some(path) = &opts.image {
        use tokio::io::AsyncReadExt;
        let meta = tokio::fs::symlink_metadata(path)
            .await
            .map_err(|e| e.to_string())?;
        if !meta.is_file()
            || meta.len() > 16 * 1024 * 1024
            || !path
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("png"))
        {
            return Err("--image 仅支持不超过 16 MB 的普通 PNG 文件".into());
        }
        let mut signature = [0; 8];
        tokio::fs::File::open(path)
            .await
            .map_err(|e| e.to_string())?
            .read_exact(&mut signature)
            .await
            .map_err(|e| e.to_string())?;
        if &signature != b"\x89PNG\r\n\x1a\n" {
            return Err("无效的 PNG 文件头".into());
        }
    }
    let folder = opts.folder.is_some();
    let mut source = opts.file.or(opts.image).or(opts.folder);
    let outgoing = source.is_some();
    println!("LISTEN {}", node.addr());
    node.discover().await.map_err(|e| e.to_string())?;
    while let Some(event) = events.recv().await {
        match event {
            Event::Online { peer } if peer.addr == addr => {
                println!("PEER {:?} {:?}", peer.client, peer.charset);
                if let Some(path) = source.take() {
                    if folder {
                        let tree = utalk_core::Folder::inspect(path)
                            .await
                            .map_err(|e| e.to_string())?;
                        node.offer_folder_for(&peer, tree).await
                    } else {
                        node.offer_for(&peer, path, image).await
                    }
                    .map_err(|e| e.to_string())?;
                }
            }
            Event::Transfer { item } if item.addr == addr && item.outgoing == outgoing => {
                if chosen.is_none() && item.stage == Stage::Waiting {
                    if opts.reject_file {
                        node.cancel(item.uid.clone())
                            .await
                            .map_err(|e| e.to_string())?;
                        println!("FILE Rejected");
                        return Ok(());
                    }
                    if let Some(dir) = receive.take() {
                        node.accept(item.uid.clone(), dir)
                            .await
                            .map_err(|e| e.to_string())?;
                    }
                    chosen = Some(item.uid.clone());
                }
                if chosen.as_ref() != Some(&item.uid) {
                    continue;
                }
                println!("FILE {:?} {}/{}", item.stage, item.done, item.file.size);
                match item.stage {
                    Stage::Queued | Stage::Waiting | Stage::Transferring => {}
                    Stage::Completed => return Ok(()),
                    _ => {
                        return Err(item
                            .detail
                            .unwrap_or_else(|| format!("传输未完成 ({:?})", item.stage)));
                    }
                }
            }
            Event::Warning { detail } => eprintln!("WARN {detail}"),
            _ => {}
        }
    }
    Err("监听已结束".into())
}

async fn run(
    opts: Options,
    node: &Handle,
    mut events: mpsc::UnboundedReceiver<Event>,
) -> Result<(), String> {
    if opts.files() {
        let limit = Duration::from_secs(opts.wait.unwrap_or(120));
        return tokio::select! {
            _=tokio::signal::ctrl_c()=>Err("已取消".into()),
            result=tokio::time::timeout(limit,transfer(opts,node,events))=>result.map_err(|_|"等待文件传输超时".to_string())?
        };
    }
    let once = opts.send.is_some() || opts.probe;
    let mut text = opts.send;
    // A dedicated reader lets Ctrl+C exit even if stdin is blocked on a line.
    let (input, mut lines) = mpsc::channel(16);
    if !once {
        std::thread::spawn(move || {
            for line in std::io::stdin().lines() {
                if input.blocking_send(line).is_err() {
                    break;
                }
            }
        });
    }
    let deadline = sleep(Duration::from_secs(opts.wait.unwrap_or(6)));
    tokio::pin!(deadline);
    println!("LISTEN {}", node.addr());
    if !once {
        println!("/refresh   /send IPv4:端口 消息   /quit")
    }
    node.discover().await.map_err(|e| e.to_string())?;
    loop {
        tokio::select! {
            _ = tokio::signal::ctrl_c() => return if once { Err("已取消".into()) } else { Ok(()) },
            _ = &mut deadline, if once => return Err("验证超时，未收到预期应答".into()),
            line = lines.recv(), if !once => {
                let Some(line) = line.transpose().map_err(|e| e.to_string())? else { return Ok(()) };
                let result = match line.trim() {
                    "/refresh" => node.discover().await,
                    "/quit" => return Ok(()),
                    line => {
                        let Some((addr, msg)) = line.strip_prefix("/send ").and_then(|s| s.split_once(' ')) else {
                            eprintln!("用法 /send IPv4:端口 消息");
                            continue;
                        };
                        let Ok(addr) = addr.parse() else {
                            eprintln!("地址格式错误");
                            continue;
                        };
                        node.send(addr, msg.into()).await
                    }
                };
                if let Err(e) = result { eprintln!("{e}") }
            }
            event = events.recv() => {
                let Some(event) = event else { return Err("监听已结束".into()) };
                report(&event);
                match event {
                    Event::Online { peer } if opts.peer.is_none_or(|a| a == peer.addr) => {
                        if opts.probe { return Ok(()) }
                        if let Some(msg) = text.take() {
                            DirectText::new(&peer, msg, None).submit(node).await.map_err(|e| e.to_string())?;
                        }
                    }
                    Event::Delivered { .. } if once => return Ok(()),
                    Event::Timeout { .. } if once => return Err("未收到匹配回执，消息可能已送达".into()),
                    _ => {}
                }
            }
        }
    }
}

#[tokio::main]
async fn main() -> ExitCode {
    let opts = Options::parse();
    let mut cfg = Config::lan(
        opts.name
            .clone()
            .unwrap_or_else(utalk_core::device_nickname),
    );
    cfg.bind = opts.bind;
    if let Some(target) = opts.peer {
        if target.ip().is_broadcast() || target.ip().is_multicast() || target.ip().is_unspecified()
        {
            eprintln!("--peer 需要单个设备的 IPv4 地址和端口");
            return ExitCode::FAILURE;
        }
        cfg.targets = vec![target];
    }
    let (tx, rx) = mpsc::unbounded_channel();
    let emit = move |e| {
        let _ = tx.send(e);
    };
    let started = if opts.secure_test {
        use utalk_core::{
            rooms,
            secure::{self, Identity, Policy},
        };
        let Ok(id) = Identity::generate() else {
            eprintln!("临时身份创建失败");
            return ExitCode::FAILURE;
        };
        println!("SECURE TEST {}", id.fingerprint());
        secure::start(
            cfg,
            rooms::Book {
                me: rooms::new_id(),
                ..Default::default()
            },
            id,
            Policy {
                require_secure: true,
                ..Default::default()
            },
            emit,
        )
        .await
    } else if opts.files() {
        utalk_core::start_with_files(cfg, emit).await
    } else {
        utalk_core::start(cfg, emit).await
    };
    let node = match started {
        Ok(node) => node,
        Err(e) => {
            eprintln!("{e}");
            return ExitCode::FAILURE;
        }
    };
    let result = run(opts, &node, rx).await;
    let stop = node.stop().await.map_err(|e| e.to_string());
    match result.and(stop) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn file_actions_require_one_peer_and_are_mutually_exclusive() {
        for cmd in ["--file", "--image", "--receive-dir"] {
            assert!(Options::try_parse_from(["cli", cmd, "a"]).is_err());
            assert!(
                Options::try_parse_from(["cli", "--peer", "127.0.0.1:2425", cmd, "a", "--probe"])
                    .is_err()
            );
            assert!(
                Options::try_parse_from(["cli", "--peer", "127.0.0.1:2425", cmd, "a"])
                    .unwrap()
                    .files()
            );
        }
        assert!(Options::try_parse_from(["cli", "--reject-file"]).is_err());
        assert!(
            Options::try_parse_from(["cli", "--peer", "127.0.0.1:2425", "--reject-file"])
                .unwrap()
                .files()
        );
        assert!(Options::try_parse_from(["cli", "--secure-test"]).is_err());
        assert!(
            Options::try_parse_from(["cli", "--folder", "abc", "--peer", "127.0.0.1:2425"])
                .is_err()
        );
        assert!(
            Options::try_parse_from([
                "cli",
                "--secure-test",
                "--folder",
                "abc",
                "--peer",
                "127.0.0.1:2425"
            ])
            .unwrap()
            .files()
        );
        assert!(!Options::try_parse_from(["cli"]).unwrap().files());
    }
}
