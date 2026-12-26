//! Manual interoperability test with one disposable Classic client, no IPMsg.
//! Only synthetic TestFolder is offered. Input commands are explicit.
use std::{
    net::{Ipv4Addr, SocketAddrV4},
    time::Duration,
};
use tokio::sync::mpsc;
use utalk_core::{Config, Event, PORT, network, rooms};
#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let local = Ipv4Addr::new(192, 0, 2, 10);
    let remote = SocketAddrV4::new(Ipv4Addr::new(192, 0, 2, 20), PORT);
    let adapters = network::interfaces()?;
    if !matches!(adapters.as_slice(),[i] if i.name=="utalk0" && i.ip==local && i.prefix==24) {
        return Err("requires isolated utalk0 test network".into());
    }
    if std::env::var("UTALK_LAB_FOLDERS").as_deref() != Ok("1") {
        return Err("set UTALK_LAB_FOLDERS=1 only in a disposable network with a test peer".into());
    }
    let cfg = Config {
        bind: SocketAddrV4::new(local, PORT),
        targets: vec![remote],
        nwt: true,
        nick: "uTalk-Lab".into(),
        department: "实验室/开发/平台".into(),
    };
    let (tx, mut rx) = mpsc::unbounded_channel();
    let book = rooms::Book {
        me: "01001001001001001001001001001001".into(),
        ..Default::default()
    };

    let h = utalk_core::start_native_only(cfg, book, Default::default(), move |e| {
        let _ = tx.send(e);
    })
    .await?;

    let mut ticks = tokio::time::interval(Duration::from_secs(5));
    let end = tokio::time::Instant::now() + Duration::from_secs(900);
    let mut contact = None;
    let mut pending = None;
    let (tx, mut input) = mpsc::channel(1);
    std::thread::spawn(move || {
        for line in std::io::stdin().lines().map_while(Result::ok) {
            if tx.blocking_send(line).is_err() {
                break;
            }
        }
    });
    loop {
        tokio::select! {
            _=tokio::time::sleep_until(end)=>break,
            _=ticks.tick()=>h.discover().await?,
            cmd=input.recv()=>match cmd.as_deref(){
                Some("send")=>if let Some(p)=contact.as_ref(){
                    let tree=utalk_core::Folder::inspect(std::env::current_dir()?.join("TestFolder")).await?;
                    h.offer_folder_for(p,tree).await?;
                },
                Some("accept")=>if let Some(id)=pending.take(){h.accept(id,std::env::current_dir()?.join("out")).await?},
                Some("reject")=>if let Some(id)=pending.take(){h.cancel(id).await?},
                Some("stop")|None=>break,
                _=>println!("send / accept / reject / stop"),
            },
            e=rx.recv()=>match e{
                Some(Event::Online{peer}) if peer.addr==remote&&peer.native_info.folder_port.is_some()=>{
                    println!("Classic folder port {:?}",peer.native_info.folder_port);
                    contact=Some(peer)
                },
                Some(Event::Transfer{item}) if item.folder&&item.addr==remote=>{
                    println!("{item:?}");
                    if !item.outgoing&&item.stage==utalk_core::Stage::Waiting{pending=Some(item.uid)}
                },
                None=>break,_=>{}
            }
        }
    }
    h.stop().await?;
    Ok(())
}
