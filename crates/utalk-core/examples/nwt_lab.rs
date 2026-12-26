//! Isolated two-namespace interoperability exercise. Never run on an office LAN.
use std::{
    net::{Ipv4Addr, SocketAddrV4},
    time::Duration,
};
use tokio::sync::mpsc;
use utalk_core::{Config, Event, PORT, Stage, network, rooms};

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let local = Ipv4Addr::new(192, 0, 2, 10);
    let remote = SocketAddrV4::new(Ipv4Addr::new(192, 0, 2, 20), PORT);
    let adapters = network::interfaces()?;
    if !matches!(adapters.as_slice(),[i] if i.name=="utalk0" && i.ip==local && i.prefix==24) {
        return Err("requires isolated utalk0 test network".into());
    }
    if std::env::var("UTALK_LAB_FILES").as_deref() != Ok("1") {
        return Err("set UTALK_LAB_FILES=1 only in a disposable network with a test peer".into());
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
        me: "09809809809809809809809809809801".into(),
        ..Default::default()
    };
    let h = rooms::start(cfg, book, move |e| {
        let _ = tx.send(e);
    })
    .await?;
    assert!(h.nwt_profiles());
    let dir = tempfile::tempdir()?;
    let mut sent = false;
    let mut offered = false;
    let mut confirmed = false;
    let mut received = 0;
    let mut ticks = tokio::time::interval(Duration::from_secs(15));
    let end = tokio::time::Instant::now() + Duration::from_secs(120);
    loop {
        let e = tokio::select! {
            e=rx.recv()=>e,
            _=tokio::time::sleep_until(end)=>break,
            _=ticks.tick()=>{
                h.discover().await?;
                println!("REPORT {}",serde_json::to_string(&h.diagnostics().await?)?);
                continue;
            }
        };
        match e {
            Some(Event::Online { peer }) if peer.addr == remote && peer.discovery_only => {
                println!(
                    "PEER live={} sign={} status={:?} dept={} avatar={}",
                    peer.native_chat,
                    !peer.native_info.signature.is_empty(),
                    peer.native_info.status,
                    peer.group.split('/').filter(|s| !s.is_empty()).count(),
                    peer.native_info.custom_avatar
                );
                if peer.native_info.custom_avatar
                    && !sent
                    && peer.native_file_port.is_some()
                    && let Some(device) = &peer.nwt_uid
                {
                    let data = h.native_avatar(peer.addr, device).await?;
                    println!("AVATAR {} bytes", data.len());
                }
                if peer.native_chat && !sent {
                    h.text_for(&peer, "uTalk-098 测试 & 123\n第二行".into(), None)
                        .await?;
                    sent = true;
                }
                if peer.native_chat && peer.native_file_port.is_some() && !offered {
                    for (name, data, image) in [
                        (
                            "lab.png",
                            hex::decode(
                                "89504e470d0a1a0a0000000d4948445200000001000000010804000000b51c0c020000000b4944415478da6364f80f00010501012718e3660000000049454e44ae426082",
                            )?,
                            true,
                        ),
                        ("lab.bin", vec![51u8; 140003], false),
                    ] {
                        let path = dir.path().join(name);
                        std::fs::write(&path, data)?;
                        h.offer_for(&peer, path, image).await?;
                    }
                    offered = true;
                }
            }
            Some(Event::Transfer { item }) if item.addr == remote => {
                println!(
                    "FILE {:?} outgoing={} size={} done={} image={} confirmed={}",
                    item.stage,
                    item.outgoing,
                    item.file.size,
                    item.done,
                    item.file.image,
                    item.image_acknowledged
                );
                if item.stage == Stage::Waiting && !item.outgoing {
                    if received >= 8 || item.file.size > 32 * 1024 * 1024 {
                        h.cancel(item.uid).await?;
                    } else {
                        received += 1;
                        h.accept(item.uid, dir.path().to_owned()).await?;
                    }
                }
            }
            Some(Event::Online { peer }) if peer.addr == remote && !peer.discovery_only => {
                return Err("IPMsg is active; this run cannot verify native-only operation".into());
            }
            Some(Event::Delivered { addr, .. }) if addr == remote => {
                confirmed = true;
                println!("TEXT confirmed");
            }
            Some(Event::Incoming { addr, text, .. }) if addr == remote => {
                println!("TEXT received {} characters", text.chars().count())
            }
            Some(Event::Timeout { .. }) => println!("TEXT timed out"),
            Some(Event::Offline { .. }) => println!("OFFLINE"),
            Some(_) => {}
            None => break,
        }
    }
    h.stop().await?;
    if !(sent && confirmed && offered) {
        return Err("missing handshake, text acknowledgement or file capability".into());
    }
    Ok(())
}
