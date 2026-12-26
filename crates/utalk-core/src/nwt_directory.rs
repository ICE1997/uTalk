//! Native contacts and direct text over a bounded local JSON Lines interface.
use super::*;
use serde_json::json;
use std::{
    io::{BufRead, BufReader, Write},
    path::Path,
    process::{Child, Command, Stdio},
    sync::mpsc::{self as pipe, SyncSender},
    thread,
};

#[derive(serde::Deserialize, Debug)]
pub(super) struct NativeEvent {
    pub ip: Ipv4Addr,
    pub uid: String,
    #[serde(flatten)]
    pub payload: Payload,
}

#[derive(serde::Deserialize, Debug)]
#[serde(untagged)]
pub(super) enum Payload {
    Profile {
        name: String,
        department: String,
        #[serde(default)]
        chat: bool,
    },
    Message {
        message: u64,
        text: String,
    },
    Ack {
        ack: u64,
    },
    Failed {
        failed: u64,
    },
    Quit {
        quit: bool,
    },
    Lost {
        lost: bool,
    },
}

pub(super) struct Worker {
    child: Child,
    requests: SyncSender<String>,
    answers: mpsc::Receiver<NativeEvent>,
    pub active: Arc<AtomicBool>,
}

impl Worker {
    pub async fn start(path: &Path, init: serde_json::Value) -> io::Result<Self> {
        let mut cmd = Command::new(path.join("python.exe"));
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x08000000);
        }
        let mut child = cmd
            .current_dir(path)
            .args(["-I", "-B", "-u"])
            .arg(path.join("directory.py"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        let mut input = child.stdin.take().unwrap();
        let output = child.stdout.take().unwrap();
        let (requests, stream) = pipe::sync_channel::<String>(512);
        let (send, answers) = mpsc::channel(256);
        let service = Self {
            child,
            requests,
            answers,
            active: Arc::new(AtomicBool::new(true)),
        };
        let (ready, wait) = oneshot::channel();
        thread::Builder::new()
            .name("directory-input".into())
            .spawn(move || {
                for request in stream {
                    if writeln!(input, "{request}").is_err() {
                        break;
                    }
                }
            })?;
        thread::Builder::new()
            .name("directory-output".into())
            .spawn(move || {
                let mut lines = BufReader::new(output).lines().map_while(io::Result::ok);
                if lines.next().as_deref() != Some(r#"{"ready":true}"#) {
                    return;
                }
                let _ = ready.send(());
                for line in lines {
                    if let Ok(card) = serde_json::from_str(&line)
                        && send.blocking_send(card).is_err()
                    {
                        break;
                    }
                }
            })?;
        service
            .requests
            .try_send(init.to_string())
            .map_err(io::Error::other)?;
        tokio::time::timeout(Duration::from_secs(4), wait)
            .await
            .map_err(io::Error::other)?
            .map_err(io::Error::other)?;
        Ok(service)
    }

    pub fn observe(&self, ip: Ipv4Addr, uid: &str, subnet: Ipv4Addr) {
        let _ = self
            .requests
            .try_send(json!({"ip":ip,"uid":uid,"subnet":subnet}).to_string());
    }

    pub fn message(&self, ip: Ipv4Addr, uid: &str, id: u64, text: &str) -> Result<()> {
        self.requests
            .try_send(json!({"ip":ip,"uid":uid,"message":id,"text":text}).to_string())
            .map_err(|_| Error::Full)
    }

    pub fn ack(&self, ip: Ipv4Addr, uid: &str, id: u64) {
        let _ = self
            .requests
            .try_send(json!({"ip":ip,"uid":uid,"ack":id}).to_string());
    }

    pub fn reset(&self) -> bool {
        self.requests
            .try_send(json!({"reset":true}).to_string())
            .is_ok()
    }

    pub fn next(&mut self) -> std::result::Result<NativeEvent, mpsc::error::TryRecvError> {
        self.answers.try_recv()
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.active.store(false, Ordering::Relaxed);
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    #[ignore = "requires native-directory/prepare.py .local/nwt-runtime and loopback UDP 9012"]
    async fn directory_process_roundtrip() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../.local/nwt-runtime")
            .canonicalize()
            .unwrap();
        let a = Ipv4Addr::LOCALHOST;
        let b = Ipv4Addr::new(127, 0, 0, 2);
        let init = |ip, id: &str, name| json!({"bind":ip, "uid":id.repeat(32), "instance":id.repeat(16), "name":name,"department":"总部/研发/平台"});
        let mut first = Worker::start(&path, init(a, "a", "甲")).await.unwrap();
        let second = Worker::start(&path, init(b, "b", "乙 & 二")).await.unwrap();
        let subnet = Ipv4Addr::new(127, 255, 255, 255);
        first.observe(b, &"b".repeat(32), subnet);
        second.observe(a, &"a".repeat(32), subnet);
        let result = tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                if let Ok(card) = first.next() {
                    break card;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .unwrap();
        assert_eq!(result.ip, b);
        assert!(
            matches!(result.payload, Payload::Profile {name, department,chat:true} if name=="乙 & 二" && department=="总部/研发/平台")
        );
        assert!(first.reset());
        drop(first);
        Worker::start(&path, init(a, "a", "甲")).await.unwrap();
    }
    #[tokio::test]
    #[ignore = "requires native-directory/prepare.py .local/nwt-runtime, loopback UDP 9011 and 9012"]
    async fn directory_process_announcement_profile_then_chat() {
        tokio::time::timeout(Duration::from_secs(20), profile_then_chat())
            .await
            .unwrap();
    }

    async fn receive_event(worker: &mut Worker) -> Payload {
        loop {
            match worker.next() {
                Ok(event) => return event.payload,
                Err(mpsc::error::TryRecvError::Empty) => {
                    tokio::time::sleep(Duration::from_millis(10)).await
                }
                Err(err) => panic!("{err}"),
            }
        }
    }

    async fn profile_then_chat() {
        use utalk_protocol::nwt as wire;
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../.local/nwt-runtime")
            .canonicalize()
            .unwrap();
        let a = Ipv4Addr::LOCALHOST;
        let b = Ipv4Addr::new(127, 0, 0, 2);
        let subnet = Ipv4Addr::new(127, 255, 255, 255);
        let mut other = Worker::start(&path,json!({"bind":b, "uid":"b".repeat(32), "instance":"f".repeat(16), "name":"林工","department":"总部/开发/平台"})).await.unwrap();
        let announce = UdpSocket::bind((b, wire::PORT)).await.unwrap();
        let mut cfg = Config::local("甲".into());
        cfg.nwt = true;
        let (send, mut events) = mpsc::unbounded_channel();
        let handle = start_with_files(cfg, move |e| {
            let _ = send.send(e);
        })
        .await
        .unwrap();
        assert!(handle.nwt_profiles());
        let addr = Addr::new(b, handle.addr().port());
        let chat = UdpSocket::bind(addr).await.unwrap();
        handle.set_targets(vec![addr]).await.unwrap();
        let mut data = [0; wire::SIZE];
        let (_, local) = announce.recv_from(&mut data).await.unwrap();
        let uid = wire::device_id(&data[30..62]).unwrap();
        let mut reply = wire::encode(wire::Presence::Answer, subnet, &[b'b'; 32], &[b'f'; 16]);
        reply[280..].fill(0);
        announce.send_to(&reply, local).await.unwrap();
        other.observe(a, &uid, subnet);
        assert!(
            matches!(events.recv().await,Some(Event::Online{peer}) if peer.discovery_only && !peer.native_profile)
        );
        assert!(
            matches!(events.recv().await,Some(Event::Online{peer}) if peer.discovery_only && peer.native_profile && peer.native_chat && peer.nick=="林工" && peer.group=="总部/开发/平台")
        );
        // No IPMsg introduction or answer has arrived. All content travels over ENet.
        assert!(matches!(
            receive_event(&mut other).await,
            Payload::Profile { chat: true, .. }
        ));
        let selected = "b".repeat(32);
        assert!(
            handle
                .native_text(addr, "c".repeat(32), "wrong recipient".into(), None)
                .await
                .is_err()
        );
        assert!(
            handle
                .native_text(addr, selected.clone(), "a".repeat(4097), None)
                .await
                .is_err()
        );
        let body = "原生 & <消息> 🐈\n第二行";
        handle
            .native_text(addr, selected.clone(), body.into(), None)
            .await
            .unwrap();
        let Some(Event::Outgoing { id, text, .. }) = events.recv().await else {
            panic!()
        };
        assert_eq!(text, body);
        assert!(
            matches!(receive_event(&mut other).await,Payload::Message{message,text} if message==id && text==body)
        );
        // An IPMsg receipt with the same number must not confirm a native message.
        let forged = format!("1@shiyeline:123:u:pc:33:{id}\0");
        chat.send_to(forged.as_bytes(), handle.addr())
            .await
            .unwrap();
        other.ack(a, &uid, id + 1);
        assert!(
            tokio::time::timeout(Duration::from_millis(250), events.recv())
                .await
                .is_err()
        );
        other.ack(a, &uid, id);
        assert!(
            matches!(events.recv().await,Some(Event::Delivered{id:delivered,..}) if delivered==id)
        );

        let number = u64::MAX - 1;
        for _ in 0..2 {
            other.message(a, &uid, number, "收到").unwrap();
        }
        assert!(
            matches!(events.recv().await,Some(Event::Incoming{id,text,..}) if id==number && text=="收到")
        );
        for _ in 0..2 {
            assert!(matches!(receive_event(&mut other).await,Payload::Ack{ack} if ack==number));
        }
        other.message(a, &uid, number, "新内容").unwrap();
        assert!(
            matches!(events.recv().await,Some(Event::Incoming{id,text,..}) if id==number && text=="新内容")
        );
        assert!(matches!(receive_event(&mut other).await,Payload::Ack{ack} if ack==number));
        let quote = Quote {
            packet: number,
            mine: false,
            excerpt: "新内容".into(),
            local: None,
        };
        handle
            .native_text(addr, selected, "好的".into(), Some(quote))
            .await
            .unwrap();
        let Some(Event::Reply {
            id: reply_id,
            outgoing: true,
            ..
        }) = events.recv().await
        else {
            panic!()
        };
        assert!(
            matches!(receive_event(&mut other).await,Payload::Message{message,text} if message==reply_id && text=="> 新内容\n好的")
        );
        // Do not send an IPMsg fallback after a missing ACK.
        assert!(matches!(events.recv().await,Some(Event::Timeout{id,..}) if id==reply_id));
        let mut buffer = [0; 8192];
        while let Ok((len, _)) = chat.try_recv_from(&mut buffer) {
            assert!(matches!(
                IpMsg::new("u", "pc")
                    .unwrap()
                    .decode(&buffer[..len])
                    .unwrap()
                    .body,
                Body::Online { .. }
            ));
        }
        handle
            .native_text(addr, "b".repeat(32), "互通切换".into(), None)
            .await
            .unwrap();
        let Some(Event::Outgoing { id: upgrade_id, .. }) = events.recv().await else {
            panic!()
        };
        assert!(
            matches!(receive_event(&mut other).await,Payload::Message{message,..} if message==upgrade_id)
        );
        let hello = format!("1@shiyeline:99:u:pc:3:user\0default\0{}\0", "B".repeat(32));
        chat.send_to(hello.as_bytes(), handle.addr()).await.unwrap();
        other.ack(a, &uid, upgrade_id);
        assert!(
            matches!(events.recv().await,Some(Event::Online{peer}) if !peer.discovery_only && peer.native_profile && peer.native_chat && peer.nick=="林工" && peer.group=="总部/开发/平台")
        );
        assert!(matches!(events.recv().await,Some(Event::Delivered{id,..}) if id==upgrade_id));
        handle
            .set_policy(secure::Policy {
                require_secure: true,
                ..Default::default()
            })
            .await
            .unwrap();
        assert!(!handle.nwt_profiles());
        let occupied = UdpSocket::bind((a, wire::TRANSPORT)).await.unwrap();
        handle.set_policy(secure::Policy::default()).await.unwrap();
        assert!(!handle.nwt_profiles());
        assert!(handle.nwt_enabled());
        drop(occupied);
        handle
            .set_policy(secure::Policy {
                require_secure: true,
                ..Default::default()
            })
            .await
            .unwrap();
        handle.set_policy(secure::Policy::default()).await.unwrap();
        assert!(handle.nwt_profiles());
        handle.stop().await.unwrap();
        assert!(!handle.nwt_profiles());
    }
}
