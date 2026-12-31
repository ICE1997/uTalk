//! User-confirmed broadcasts and forwards share direct ordering. Decide whether
//! to persist before the first handoff. Never replay an ambiguous live send.
use super::{Route, Selection, completed, completed_folder, modified, saved_folder};
use crate::{Error, Result, routing::DirectText};
use futures_util::future::join_all;
use serde::{Deserialize, Serialize};
use tokio::sync::OnceCell;
use utalk_core::{CheckedOffer, Handle, Peer, takes_folders};
use utalk_storage::{
    History,
    journal::{ECHO_KEY, peer_key},
    outbox::{Entry, QueuedInline},
};

#[derive(Deserialize)]
pub struct Destination {
    pub key: String,
    pub wait: bool,
}

pub struct Dispatch<'a> {
    pub db: &'a History,
    pub handoffs: &'a crate::Handoffs,
    pub handle: Option<&'a Handle>,
    pub authorize: &'a (dyn Fn(&str, &Peer) -> Result<()> + Sync),
}

impl Dispatch<'_> {
    async fn deferred(&self, peer: &Peer, target: &Destination) -> Result<bool> {
        (self.authorize)(&target.key, peer)?;
        if peer.changed || target.key == ECHO_KEY || peer_key(peer)? != target.key {
            return Err(Error::RouteChanged);
        }
        Ok(target.wait || self.handle.is_none() || self.db.has_pending(&target.key).await?)
    }
}

#[derive(Serialize, Default)]
pub struct Report {
    pub submitted: Vec<String>,
    pub failures: Vec<String>,
    pub queued: usize,
}

impl Report {
    fn record(&mut self, result: Result<String>) {
        match result {
            Ok(uid) => self.submitted.push(uid),
            Err(e) => self.failures.push(e.to_string()),
        }
    }
}

pub struct Broadcast {
    peers: Vec<Peer>,
    text: String,
    pictures: Vec<bool>,
}

impl Broadcast {
    pub fn new(peers: Vec<Peer>, text: String, has_files: bool) -> Result<Self> {
        if peers.is_empty()
            || peers.len() > 32
            || (!has_files && text.trim().is_empty())
            || peers.iter().enumerate().any(|(i, p)| {
                p.addr.port() == 0
                    || peers[..i].iter().any(|a| {
                        a.addr == p.addr
                            || (p.fingerprint.is_some() && a.fingerprint == p.fingerprint)
                    })
            })
        {
            return Err(Error::Invalid(
                "请选择 1 至 32 位不同的联系人并填写发送内容",
            ));
        }
        Ok(Self {
            peers,
            text,
            pictures: vec![],
        })
    }

    pub fn with_pictures(mut self, pictures: Vec<bool>) -> Self {
        self.pictures = pictures;
        self
    }

    fn picture(&self, index: usize) -> bool {
        self.pictures.get(index).copied().unwrap_or(false)
    }

    /// Callers that only authorize online delivery cannot create pending rows.
    pub async fn submit(
        self,
        db: &History,
        handoffs: &crate::Handoffs,
        handle: &Handle,
        files: &[Selection<'_>],
    ) -> Vec<Report> {
        let dispatch = Dispatch {
            db,
            handoffs,
            handle: Some(handle),
            authorize: &|_, _| Ok(()),
        };
        self.deliver(&dispatch, files, &[]).await
    }

    pub async fn deliver(
        &self,
        ctx: &Dispatch<'_>,
        files: &[Selection<'_>],
        routes: &[Option<Destination>],
    ) -> Vec<Report> {
        // All offline recipients use the same verified source snapshots. Online
        // sends are independent of hashing and the other recipients' locks.
        let cached = OnceCell::new();
        let count = files.len() + usize::from(!self.text.trim().is_empty());
        join_all(self.peers.iter().enumerate().map(|(i, peer)| {
            let target = routes.get(i).and_then(Option::as_ref);
            let cache = &cached;
            async move {
                self.deliver_one(ctx, peer, target, files, cache)
                    .await
                    .unwrap_or_else(|e| Report {
                        failures: vec![e.to_string(); count],
                        ..Default::default()
                    })
            }
        }))
        .await
    }

    async fn deliver_one(
        &self,
        ctx: &Dispatch<'_>,
        peer: &Peer,
        target: Option<&Destination>,
        files: &[Selection<'_>],
        cache: &OnceCell<Vec<Entry>>,
    ) -> Result<Report> {
        let key = peer_key(peer)?;
        if files.iter().any(|f| f.folder.is_some()) && !takes_folders(peer) {
            return Err(Error::Invalid("对方不能接收文件夹"));
        }
        let _turn = ctx.handoffs.direct(&key).await;
        if let Some(target) = target {
            if ctx.deferred(peer, target).await? {
                let entries = cache.get_or_try_init(|| self.snapshots(files)).await?;
                (ctx.authorize)(&key, peer)?;
                let ids = ctx.db.schedule_composition(&key, peer, entries).await?;
                return Ok(Report {
                    queued: ids.len(),
                    ..Default::default()
                });
            }
        } else if ctx.db.has_pending(&key).await? {
            return Err(Error::Invalid("请先处理该会话的待发消息"));
        }
        if peer.changed
            || (!files.is_empty() && peer.discovery_only && peer.native_file_port.is_none())
        {
            return Err(Error::RouteChanged);
        }
        let h = ctx
            .handle
            .ok_or(Error::Offline)?
            .expecting(peer.fingerprint.clone());
        let mut report = Report::default();
        if !self.text.trim().is_empty() {
            report.record(
                DirectText::batch(peer, self.text.clone(), &h)
                    .await
                    .map_err(Error::from),
            );
        }
        for (index, file) in files.iter().enumerate() {
            report.record(file.send_direct(&h, peer, self.picture(index)).await);
        }
        Ok(report)
    }

    async fn snapshots(&self, files: &[Selection<'_>]) -> Result<Vec<Entry>> {
        let mut entries = Vec::new();
        if !self.text.trim().is_empty() {
            entries.push(Entry::Text {
                text: self.text.clone(),
                reply: None,
            });
        }
        for (index, file) in files.iter().enumerate() {
            file.check().await?;
            let checked = CheckedOffer::inspect(file.path).await?;
            if checked.folder().is_some() && self.picture(index) {
                return Err(Error::Invalid("文件夹不能作为图片发送"));
            }
            file.check().await?;
            let snapshot = checked.snapshot().clone();
            entries.push(if self.picture(index) {
                Entry::Rich {
                    parts: vec![QueuedInline::Picture(snapshot)],
                    reply: None,
                }
            } else {
                Entry::File(snapshot)
            });
        }
        Ok(entries)
    }
}

/// A saved attachment that a forward sends.
enum Saved {
    /// A received or sent folder, by transfer uid.
    Folder(String),
    File {
        path: std::path::PathBuf,
        image: bool,
    },
}

#[derive(Deserialize)]
pub struct ForwardPlan {
    pub source: String,
    pub peer: Peer,
    pub target: Destination,
    items: Vec<ForwardItem>,
}

#[derive(Deserialize)]
struct ForwardItem {
    ids: Vec<i64>,
    text: Option<String>,
}

#[derive(Serialize)]
pub struct ForwardReport {
    pub queued: bool,
    pub errors: Vec<Option<String>>,
}

impl ForwardPlan {
    pub async fn deliver(&self, ctx: &Dispatch<'_>) -> Result<ForwardReport> {
        let key = &self.target.key;
        if key == &self.source
            || !(1..=64).contains(&self.items.len())
            || self.items.iter().any(|item| {
                !(1..=20).contains(&item.ids.len()) || (item.text.is_none() && item.ids.len() != 1)
            })
        {
            return Err(Error::Invalid("请重新选择转发内容"));
        }
        let _turn = ctx.handoffs.direct(key).await;
        let queued = ctx.deferred(&self.peer, &self.target).await?;
        let mut errors = Vec::with_capacity(self.items.len());
        if queued {
            let mut entries = Vec::new();
            let mut origins = Vec::new();
            for item in &self.items {
                entries.push(self.snapshot(ctx.db, item).await?);
                origins.push(item.ids.clone());
            }
            (ctx.authorize)(key, &self.peer)?;
            ctx.db
                .schedule_forward(key, &self.peer, &entries, &self.source, &origins)
                .await?;
            errors.resize(self.items.len(), None);
        } else {
            let h = ctx
                .handle
                .ok_or(Error::Offline)?
                .expecting(self.peer.fingerprint.clone());
            for item in &self.items {
                errors.push(self.send(ctx, &h, item).await.err().map(|e| e.to_string()));
            }
        }
        Ok(ForwardReport { queued, errors })
    }

    async fn send(&self, ctx: &Dispatch<'_>, h: &Handle, item: &ForwardItem) -> Result<()> {
        (ctx.authorize)(&self.target.key, &self.peer)?;
        if let Some(text) = &item.text {
            for &id in &item.ids {
                if ctx.db.get_message(&self.source, id).await?.recalled {
                    return Err(Error::Recalled);
                }
            }
            DirectText::new(&self.peer, text.clone(), None)
                .submit(h)
                .await?;
        } else {
            match self.attachment(ctx.db, item.ids[0]).await? {
                Saved::Folder(uid) => {
                    let tree = saved_folder(ctx.db, &uid).await?;
                    h.offer_folder_for(&self.peer, tree).await?;
                }
                Saved::File { path, image } => {
                    Route::Direct(&self.peer).send(h, path, image).await?;
                }
            }
        }
        Ok(())
    }

    async fn attachment(&self, db: &History, id: i64) -> Result<Saved> {
        let message = db.get_message(&self.source, id).await?;
        if message.recalled {
            return Err(Error::Recalled);
        }
        let item = message.transfer.ok_or(Error::Unavailable)?;
        if item.folder {
            if !takes_folders(&self.peer) {
                return Err(Error::Invalid("对方不能接收文件夹"));
            }
            // The send inspects the folder again; there is no single mtime.
            return Ok(Saved::Folder(item.uid));
        }
        let (path, meta) = completed(db, &item.uid, item.file.image).await?;
        if item.outgoing && modified(&meta)? != item.file.modified {
            return Err(Error::FileChanged);
        }
        Ok(Saved::File {
            path,
            image: item.file.image,
        })
    }

    async fn snapshot(&self, db: &History, item: &ForwardItem) -> Result<Entry> {
        if let Some(text) = &item.text {
            return Ok(Entry::Text {
                text: text.clone(),
                reply: None,
            });
        }
        let (path, image, folder) = match self.attachment(db, item.ids[0]).await? {
            Saved::Folder(uid) => (completed_folder(db, &uid).await?, false, true),
            Saved::File { path, image } => (path, image, false),
        };
        let checked = CheckedOffer::inspect(&path).await?;
        if checked.folder().is_some() != folder {
            return Err(Error::FileChanged);
        }
        let snapshot = checked.snapshot().clone();
        Ok(if image {
            Entry::Rich {
                parts: vec![QueuedInline::Picture(snapshot)],
                reply: None,
            }
        } else {
            Entry::File(snapshot)
        })
    }
}
