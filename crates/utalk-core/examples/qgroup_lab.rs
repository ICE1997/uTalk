//! Disposable native-only group interoperability fixture. No IPMsg or persisted profile.
//! Run only on the two-endpoint test link in docs/compatibility.md.
use rooms::{Edit, Post, Seat, new_id};
use std::{
    net::{Ipv4Addr, SocketAddrV4},
    time::Duration,
};
use tokio::sync::mpsc;
use utalk_core::{Config, Event, PORT, Stage, network, rooms};

async fn command(
    handle: &utalk_core::Handle,
    cmd: &str,
    contact: &str,
    seat: Option<&Seat>,
) -> Result<(), utalk_core::Error> {
    if cmd == "create" {
        return handle
            .edit_room(Edit::Save {
                id: format!("nwt:{}", new_id()),
                version: 0,
                name: "uTalk 测试群".into(),
                members: vec![contact.into()],
                announcement: "原生群公告".into(),
            })
            .await;
    }
    let s = seat.ok_or(utalk_core::Error::Room("等待建群或收到邀请"))?;
    let id = s.room.id.clone();
    let version = s.room.version;
    match cmd {
        "join" => handle.edit_room(Edit::Join { id }).await,
        "leave" => handle.edit_room(Edit::Leave { id }).await,
        "rename" => {
            handle
                .edit_room(Edit::Save {
                    id,
                    version,
                    name: "群聊联调".into(),
                    members: vec![contact.into()],
                    announcement: "公告更新".into(),
                })
                .await
        }
        "text" | "image" | "file" | "folder" => {
            let post = Post {
                room: id,
                version,
                id: new_id(),
                text: "uTalk-QG hello & 群消息".into(),
                mentions: vec![],
                reply: None,
            };
            let dir = std::env::current_dir()?;
            match cmd {
                "folder" => {
                    handle
                        .post_folder(
                            post,
                            utalk_core::Folder::inspect(dir.join("sample-tree")).await?,
                        )
                        .await
                }
                "file" => {
                    handle
                        .post(post, Some((dir.join("sample.bin"), false)))
                        .await
                }
                "image" => {
                    handle
                        .post(post, Some((dir.join("sample.png"), true)))
                        .await
                }
                _ => handle.post(post, None).await,
            }
        }
        _ => Err(utalk_core::Error::Room(
            "可用命令 create, join, text, image, file, folder, accept, rename, leave, stop",
        )),
    }
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let local = Ipv4Addr::new(192, 0, 2, 10);
    let remote = SocketAddrV4::new(Ipv4Addr::new(192, 0, 2, 20), PORT);
    let adapters = network::interfaces()?;
    if !matches!(adapters.as_slice(),[i] if i.name=="utalk0" && i.ip==local && i.prefix==24) {
        return Err("requires isolated utalk0 test network".into());
    }
    if std::env::var("UTALK_LAB_GROUPS").as_deref() != Ok("1") {
        return Err("set UTALK_LAB_GROUPS=1 only in a disposable network with a test peer".into());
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
    let mut contact = None::<String>;
    let mut group = None::<Seat>;
    let mut pending = None;
    let (tx, mut input) = mpsc::channel(1);
    std::thread::spawn(move || {
        for line in std::io::stdin().lines().map_while(Result::ok) {
            if tx.blocking_send(line).is_err() {
                break;
            }
        }
    });
    let mut ticks = tokio::time::interval(Duration::from_secs(15));
    let end = tokio::time::Instant::now() + Duration::from_secs(900);
    loop {
        let e = tokio::select! {
            e=rx.recv()=>e,
            _=tokio::time::sleep_until(end)=>break,
            _=ticks.tick()=>{h.discover().await?;continue}
            line=input.recv()=>{
                let Some(line)=line else{break};
                if line.trim()=="stop"{break}
                if line.trim()=="accept" {
                  if let Some(uid)=pending.take(){
                    println!("{:?}",h.accept(uid,std::env::current_dir()?.join("received")).await);
                  }
                  continue
                }
                if let Some(uid)=contact.as_deref(){
                    println!("{:?}",command(&h,line.trim(),uid,group.as_ref()).await);
                }else{println!("waiting for isolated Classic session")}
                continue
            }
        };
        match e {
            Some(Event::Online { peer })
                if peer.addr == remote && peer.native_chat && peer.native_info.groups =>
            {
                println!(
                    "CLASSIC groups={} files={}",
                    peer.native_info.groups,
                    peer.native_file_port.is_some()
                );
                contact = peer.nwt_uid;
            }
            Some(Event::Space(u)) => match *u {
                rooms::Update::Roster(s) => {
                    println!(
                        "ROOM {:?} {} {} {:?}",
                        s.state,
                        s.room.name,
                        s.room.members.iter().filter(|m| m.joined).count(),
                        s.native
                    );
                    group = Some(s)
                }
                rooms::Update::Message {
                    text,
                    details,
                    file,
                    ..
                } => {
                    println!(
                        "GROUP {} {text} {:?}",
                        details.author.nick, details.deliveries
                    );
                    if let Some(t) = file
                        && !t.outgoing
                    {
                        println!("Enter accept to receive this attachment in ./received");
                        pending = Some(t.uid);
                    }
                }
                _ => (),
            },
            Some(Event::Transfer { item })
                if matches!(item.stage, Stage::Completed | Stage::Failed) =>
            {
                println!(
                    "TRANSFER {:?} {} {} resumed={} retained={}",
                    item.stage, item.file.name, item.file.size, item.resumed, item.retained
                )
            }
            Some(Event::Warning { detail }) => println!("warning {detail}"),
            None => break,
            _ => (),
        }
    }
    h.stop().await?;
    Ok(())
}
