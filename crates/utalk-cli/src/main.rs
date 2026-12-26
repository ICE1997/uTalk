use clap::Parser;
use std::{net::SocketAddrV4, process::ExitCode, time::Duration};
use tokio::{sync::mpsc, time::sleep};
use utalk_core::{Config, Event, Handle, Peer};

#[derive(Parser, Debug)]
#[command(version, about = "uTalk IPMsg 中文互通验证工具（明文）")]
struct Options {
    /// 本机监听地址
    #[arg(long, default_value = "0.0.0.0:2425")]
    bind: SocketAddrV4,
    /// 只向指定的 IPv4:端口 发送上线和下线通知。省略时广播
    #[arg(long)]
    peer: Option<SocketAddrV4>,
    #[arg(long, default_value = "uTalk")]
    name: String,
    /// 在限时内验证发现，成功则退出
    #[arg(long, conflicts_with = "send")]
    probe: bool,
    /// 只向响应发现的指定 peer 发送一条消息，收到协议回执后退出
    #[arg(long, requires = "peer")]
    send: Option<String>,
    /// 单次验证超时秒数
    #[arg(long,default_value_t=6,value_parser=clap::value_parser!(u64).range(1..=300))]
    wait: u64,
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
        Event::Offline { addr } => println!("OFFLINE {addr}"),
        Event::Incoming { addr, id, text } => println!("IN {addr} #{id} {text:?}"),
        Event::Outgoing { addr, id, .. } => println!("OUT {addr} #{id}"),
        Event::Delivered { addr, id } => println!("ACK {addr} #{id}"),
        Event::Timeout { addr, id } => println!("TIMEOUT {addr} #{id}"),
        Event::Transfer { item } => println!("FILE {} {:?}", item.uid, item.stage),
        Event::Warning { detail } => eprintln!("WARN {detail}"),
    }
}

async fn run(
    opts: Options,
    node: &Handle,
    mut events: mpsc::UnboundedReceiver<Event>,
) -> Result<(), String> {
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
    let deadline = sleep(Duration::from_secs(opts.wait));
    tokio::pin!(deadline);
    println!("LISTEN {}", node.addr());
    if !once {
        println!("/refresh   /send IPv4:端口 消息   /quit")
    }
    node.discover().await.map_err(|e| e.to_string())?;
    loop {
        tokio::select! {
            _=tokio::signal::ctrl_c()=>return if once{Err("已取消".into())}else{Ok(())},
            _=&mut deadline,if once=>return Err("验证超时，未收到预期应答".into()),
            line=lines.recv(),if !once=>{
                let Some(line)=line.transpose().map_err(|e|e.to_string())? else{return Ok(())};
                let result=match line.trim(){
                    "/refresh"=>node.discover().await,
                    "/quit"=>return Ok(()),
                    line=>{
                        let Some((addr,msg))=line.strip_prefix("/send ").and_then(|s|s.split_once(' ')) else{
                            eprintln!("用法 /send IPv4:端口 消息");continue;
                        };
                        let Ok(addr)=addr.parse() else{eprintln!("地址格式错误");continue;};
                        node.send(addr,msg.into()).await
                    }
                };
                if let Err(e)=result{eprintln!("{e}")}
            }
            event=events.recv()=>{
                let Some(event)=event else{return Err("监听已结束".into())};
                report(&event);
                match event{
                    Event::Online{peer} if opts.peer.is_none_or(|a| a==peer.addr)=>{
                        if opts.probe{return Ok(())}
                        if let Some(msg)=text.take(){
                            node.send(peer.addr,msg).await.map_err(|e|e.to_string())?;
                        }
                    }
                    Event::Delivered{..} if once=>return Ok(()),
                    Event::Timeout{..} if once=>return Err("未收到匹配回执，消息可能已送达".into()),
                    _=>{}
                }
            }
        }
    }
}

#[tokio::main]
async fn main() -> ExitCode {
    let opts = Options::parse();
    let mut cfg = Config::lan(opts.name.clone());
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
    let node = match utalk_core::start(cfg, move |e| {
        let _ = tx.send(e);
    })
    .await
    {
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
