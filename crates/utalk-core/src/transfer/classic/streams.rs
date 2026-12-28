//! Admit TCP streams against a live offer before starting file I/O.
use super::Native;
use crate::{
    Addr, Engine, Error, Result, Signal, Stage,
    classic::streams as tcp,
    nwt_codec as codec, resume,
    transfer::{Job, Pool, reverse},
};
use std::{
    io,
    net::{Ipv4Addr, SocketAddr},
    path::PathBuf,
    time::Duration,
};
use tokio::{fs::File, net::TcpStream, sync::oneshot};

impl Pool {
    /// Whether `ip` has anything to fetch from us over a Classic stream.
    fn serves(&self, ip: Ipv4Addr, avatar: bool) -> bool {
        avatar
            || self.active.values().any(|a| {
                a.native.is_some()
                    && (a.source.is_some() || a.waiting_folder.is_some())
                    && *a.item.addr.ip() == ip
            })
            || self.served.iter().any(|s| s.ip == ip)
    }
    pub(crate) fn native_header(&mut self, stream: TcpStream, ip: Ipv4Addr, avatar: bool) {
        if self.serves(ip, avatar) || self.reverse.expects(ip) {
            self.jobs
                .spawn(async move { Job::NativeHeader(tcp::incoming(stream).await) });
        }
    }
    /// A sender dialed back after our X_REVERSE_FILE_REQ.
    pub(in crate::transfer) fn reverse_hello(&mut self, stream: TcpStream, task: u64) {
        if let Ok(SocketAddr::V4(remote)) = stream.peer_addr() {
            self.reverse.deliver(task, *remote.ip(), stream);
        }
    }
}
impl Engine {
    pub(in crate::transfer) fn accept_native(
        &mut self,
        uid: String,
        dir: PathBuf,
        name: Option<String>,
        n: Native,
        image_limit: Option<u64>,
    ) -> Result<()> {
        let a = &self.pool.active[&uid];
        let addr = a.item.addr;
        let (service, port) = self.transfer_endpoint(&a.item, &n.device)?;
        if port != n.port {
            return Err(Error::Inactive);
        }
        let ticket = if let Some(id) = &n.share {
            service.file(
                *addr.ip(),
                &n.device,
                None,
                codec::share::request(a.item.packet, id, None),
            )?;
            Some(oneshot::channel())
        } else {
            if n.digest.is_none() {
                service.file(
                    *addr.ip(),
                    &n.device,
                    None,
                    codec::operation(a.item.packet, true, 2),
                )?
            }
            None
        };
        let a = self.pool.active.get_mut(&uid).unwrap();
        let reply = ticket.map(|(tx, rx)| {
            a.waiting_share = Some(tx);
            rx
        });
        self.pull_native(uid, dir, name, n, image_limit, reply);
        Ok(())
    }

    /// Queue the download from the sender's file port. The caller has
    /// checked the route and sent any request the sender needs first.
    pub(in crate::transfer) fn pull_native(
        &mut self,
        uid: String,
        dir: PathBuf,
        name: Option<String>,
        n: Native,
        image_limit: Option<u64>,
        reply: Option<oneshot::Receiver<u64>>,
    ) {
        let a = self.pool.active.get_mut(&uid).unwrap();
        let addr = a.item.addr;
        let port = n.port;
        a.save_as = name;
        // A rejected automatic request must not cap a later manual download.
        a.count.image_limit = image_limit;
        let size = a.item.file.size;
        let count = if n.digest.is_none() {
            a.count.with_source(resume::Source::Classic(format!(
                "{}/{}/{}\0{}",
                self.groups
                    .files
                    .get(&uid)
                    .map(|(room, _)| room.as_str())
                    .unwrap_or("file"),
                addr.ip(),
                n.device,
                a.item.file.name
            )))
        } else {
            a.count.clone()
        };
        let bind = *self.cfg.bind.ip();
        let tcp_addr = Addr::new(*addr.ip(), port);
        let fallback = self.reverse_fallback(&uid, addr, &n.device);
        let cached = self
            .pool
            .image_cache
            .iter()
            .find(|(device, hash, path)| {
                device == &n.device
                    && Some(*hash) == n.digest
                    && path.parent() == Some(dir.as_path())
            })
            .map(|(_, _, p)| p.clone());
        self.enqueue(uid.clone(), async move {
            if let (Some(path), Some(limit)) = (cached, count.image_limit)
                && let Ok(meta) = tokio::fs::symlink_metadata(&path).await
                && meta.is_file()
                && meta.len() <= limit
                && let Ok(mut file) = File::open(&path).await
                && let Ok(hash) = tcp::image_digest(&mut file, meta.len()).await
                && Some(hash) == n.digest
            {
                return Job::CachedImage(uid, path, meta.len());
            }
            Job::NativeDownload(
                uid,
                async {
                    let fid = match reply {
                        Some(rx) => tokio::time::timeout(Duration::from_secs(30), rx)
                            .await?
                            .map_err(io::Error::other)?,
                        None => n.fid,
                    };
                    let open = reverse::connect(bind, tcp_addr, fallback);
                    tcp::download_via(open, &dir, fid, size, n.digest, count).await
                }
                .await,
            )
        });
    }

    /// How to ask a direct 内网通 sender to dial back, if it published a
    /// reverse port. Group transfers keep their own sessions and stay direct.
    fn reverse_fallback(&self, uid: &str, addr: Addr, device: &str) -> Option<reverse::Fallback> {
        if self.groups.files.contains_key(uid) {
            return None;
        }
        let peer = &self.peers.get(&addr)?.0;
        peer.native_info.file_reverse_port?;
        let sender = self
            .discovery
            .native
            .as_ref()?
            .service(*addr.ip(), device)?
            .sender();
        let (ip, device) = (*addr.ip(), device.to_owned());
        Some(reverse::Fallback {
            reverse: self.pool.reverse.clone(),
            ip,
            ask: Box::new(move |task| sender.file(ip, &device, codec::reverse_file(task)).is_ok()),
            diagnostics: self.diagnostics.clone(),
        })
    }

    /// A receiver could not reach our file port and asked us to dial its
    /// reverse port (X_REVERSE_FILE_REQ). Dial once, then serve its request
    /// through the same checks as a connection it opened.
    pub(crate) fn reverse_file(&mut self, addr: Addr, task: u64, avatar: bool) {
        let ip = *addr.ip();
        let Some(port) = self
            .peers
            .get(&addr)
            .and_then(|(p, _)| p.native_info.file_reverse_port)
        else {
            return;
        };
        if !self.pool.serves(ip, avatar) {
            return;
        }
        let Some(slot) = self.pool.reverse.dial() else {
            self.diagnostics.record(Signal::ReverseFailed);
            return;
        };
        let bind = *self.cfg.bind.ip();
        let diagnostics = self.diagnostics.clone();
        self.pool.jobs.spawn(async move {
            let _slot = slot;
            let result = tcp::reverse(bind, Addr::new(ip, port), task).await;
            diagnostics.record(if result.is_ok() {
                Signal::ReverseDialed
            } else {
                Signal::ReverseFailed
            });
            Job::NativeHeader(result.map(|(stream, fid)| (stream, tcp::Request::File(fid))))
        });
    }

    pub(in crate::transfer) fn serve_native(&mut self, stream: TcpStream, fid: u64) {
        if fid == 0 {
            return;
        }
        let Ok(SocketAddr::V4(remote)) = stream.peer_addr() else {
            return;
        };
        if let Some((id, _, bytes)) = &self.discovery.card.image
            && *id == fid
            && self
                .peers
                .values()
                .any(|(p, _)| p.native_chat && !p.changed && p.addr.ip() == remote.ip())
        {
            let bytes = bytes.clone();
            self.pool.jobs.spawn(async move {
                let _ = tcp::send_avatar(stream, fid, &bytes).await;
                Job::Avatar
            });
            return;
        }
        let Some(a) = self.pool.active.values().find(|a| {
            a.item.outgoing
                && !a.item.folder
                && a.item.stage == Stage::Waiting
                && a.item.addr.ip() == remote.ip()
                && a.native.as_ref().is_some_and(|n| n.fid == fid)
        }) else {
            return self.serve_again(stream, *remote.ip(), fid);
        };
        let n = a.native.as_ref().unwrap();
        if !matches!(self.transfer_endpoint(&a.item,&n.device),Ok((_,port)) if port==n.port) {
            return;
        }
        let uid = a.item.uid.clone();
        let a = self.pool.active.get_mut(&uid).unwrap();
        let Some(source) = (if a.item.group_share.is_some() {
            a.source.clone()
        } else {
            a.source.take()
        }) else {
            return;
        };
        let size = a.item.file.size;
        let modified = a.item.file.modified;
        let count = a.count.clone();
        let expected = a.snapshot.clone();
        self.enqueue(uid.clone(), async move {
            if let Some(snapshot) = expected {
                let mut file = source.for_validation().await;
                if let Err(e) = crate::transfer::checked::validate_file(&snapshot, &mut file).await
                {
                    return Job::Done(uid, Err(e));
                }
            }
            Job::Done(
                uid,
                tcp::upload(stream, source, fid, size, modified, count)
                    .await
                    .map(|_| None),
            )
        });
    }

    /// Serve a direct image sent earlier in this session to the IP it went
    /// to, once its file still has the size, time and MD5 that were sent.
    /// The finished card is left as it is.
    fn serve_again(&mut self, stream: TcpStream, ip: Ipv4Addr, fid: u64) {
        let Some(s) = self
            .pool
            .served
            .iter()
            .find(|s| s.ip == ip && s.fid == fid)
            .cloned()
        else {
            return;
        };
        let count = crate::transfer::Counter::limited(self.pool.bandwidth.select(true));
        self.pool.jobs.spawn(async move {
            let _ = async {
                let mut file = File::open(&s.path).await?;
                let meta = file.metadata().await?;
                if !meta.is_file()
                    || meta.len() != s.size
                    || tcp::image_digest(&mut file, s.size).await? != s.digest
                {
                    return Err(io::Error::other(crate::transfer::SourceChange::File));
                }
                tcp::upload(stream, file, fid, s.size, s.modified, count).await
            }
            .await;
            // Detached like an avatar: no transfer follows this stream.
            Job::Avatar
        });
    }
}
