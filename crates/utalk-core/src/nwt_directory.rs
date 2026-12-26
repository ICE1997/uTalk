//! Optional contact card service, isolated from message and file handling.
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
pub(super) struct Profile {
    pub ip: Ipv4Addr,
    pub uid: String,
    #[serde(default)]
    pub quit: bool,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub department: String,
}

pub(super) struct Worker {
    child: Child,
    requests: SyncSender<String>,
    answers: mpsc::Receiver<Profile>,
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

    pub fn reset(&self) -> bool {
        self.requests
            .try_send(json!({"reset":true}).to_string())
            .is_ok()
    }

    pub fn next(&mut self) -> std::result::Result<Profile, mpsc::error::TryRecvError> {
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
        assert_eq!(result.name, "乙 & 二");
        assert_eq!(result.department, "总部/研发/平台");
        assert!(first.reset());
        drop(first);
        Worker::start(&path, init(a, "a", "甲")).await.unwrap();
    }
    #[tokio::test]
    #[ignore = "requires native-directory/prepare.py .local/nwt-runtime, loopback UDP 9011 and 9012"]
    async fn directory_process_announcement_profile_then_chat() {
        tokio::time::timeout(Duration::from_secs(10), profile_then_chat())
            .await
            .unwrap();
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
        let other = Worker::start(&path,json!({"bind":b, "uid":"b".repeat(32), "instance":"f".repeat(16), "name":"林工","department":"总部/开发/平台"})).await.unwrap();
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
            matches!(events.recv().await,Some(Event::Online{peer}) if peer.discovery_only && peer.native_profile && peer.nick=="林工" && peer.group=="总部/开发/平台")
        );
        assert!(handle.send(addr, "不可发送".into()).await.is_err());
        let hello = format!("1@shiyeline:99:u:pc:3:user\0default\0{}\0", "B".repeat(32));
        chat.send_to(hello.as_bytes(), handle.addr()).await.unwrap();
        assert!(matches!(events.recv().await, Some(Event::Offline { .. })));
        assert!(
            matches!(events.recv().await,Some(Event::Online{peer}) if !peer.discovery_only && peer.native_profile && peer.nick=="林工" && peer.group=="总部/开发/平台")
        );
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
