//! Resolve a skip-on-conflict destination off the actor. A second command
//! checks that the invitation is still pending and belongs to the same attempt.
use super::{Conflict, Pool, Stage};
use crate::{Action, Engine, Error, Handle, Result};
use std::{io, path::PathBuf, sync::Arc};
use tokio::sync::oneshot;

pub(crate) struct PendingDestination {
    pub(super) name: String,
    pub(super) attempt: Arc<()>,
}

pub(crate) struct Acceptance {
    pub(super) uid: String,
    pub(super) dir: PathBuf,
    pub(super) name: Option<String>,
    pub(super) policy: Conflict,
    pub(super) checked: Option<(Arc<()>, bool)>,
}

impl Handle {
    pub async fn accept(&self, uid: String, dir: PathBuf) -> Result<()> {
        self.accept_destination(uid, dir, None, Conflict::Rename)
            .await
    }
    pub async fn accept_unless_exists(&self, uid: String, dir: PathBuf) -> Result<()> {
        self.accept_destination(uid, dir, None, Conflict::Skip)
            .await
    }
    pub async fn accept_as_unless_exists(&self, uid: String, destination: PathBuf) -> Result<()> {
        self.accept_named(uid, destination, Conflict::Skip).await
    }
    pub async fn accept_as(&self, uid: String, destination: PathBuf) -> Result<()> {
        self.accept_named(uid, destination, Conflict::Rename).await
    }
    /// Destination must come from the native overwrite confirmation dialog.
    pub async fn accept_confirmed(&self, uid: String, destination: PathBuf) -> Result<()> {
        let policy = match tokio::fs::symlink_metadata(&destination).await {
            Ok(m) if m.is_file() => Conflict::Replace {
                len: m.len(),
                modified: m.modified()?,
            },
            Ok(_) => return Err(Error::File),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Conflict::Skip,
            Err(e) => return Err(e.into()),
        };
        self.accept_named(uid, destination, policy).await
    }
    async fn accept_named(
        &self,
        uid: String,
        destination: PathBuf,
        policy: Conflict,
    ) -> Result<()> {
        let name = destination
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or(Error::File)?
            .to_owned();
        let dir = destination.parent().ok_or(Error::File)?.to_owned();
        if !dir.is_absolute() || name.contains(['/', '\\', ':']) {
            return Err(Error::File);
        }
        self.accept_destination(uid, dir, Some(name), policy).await
    }

    async fn accept_destination(
        &self,
        uid: String,
        dir: PathBuf,
        name: Option<String>,
        policy: Conflict,
    ) -> Result<()> {
        let checked = if matches!(policy, Conflict::Skip) {
            let (reply, rx) = oneshot::channel();
            self.request(Action::Destination(uid.clone(), reply))
                .await?;
            let pending = rx.await.map_err(|_| Error::Closed)?;
            let path = dir.join(name.as_deref().unwrap_or(&pending.name));
            Some((pending.attempt, tokio::fs::try_exists(path).await?))
        } else {
            None
        };
        self.request(Action::Accept(Acceptance {
            uid,
            dir,
            name,
            policy,
            checked,
        }))
        .await
    }
}

impl Pool {
    pub(crate) fn destination(&mut self, uid: &str) -> Result<PendingDestination> {
        let active = self.active.get_mut(uid).ok_or(Error::Inactive)?;
        if active.item.outgoing || active.item.stage != Stage::Waiting {
            return Err(Error::Inactive);
        }
        Ok(PendingDestination {
            name: active.item.file.name.clone(),
            attempt: active
                .accept_token
                .get_or_insert_with(|| Arc::new(()))
                .clone(),
        })
    }
}

impl Engine {
    pub(crate) async fn accept_file(&mut self, choice: Acceptance) -> Result<()> {
        let Acceptance {
            uid,
            dir,
            name,
            policy,
            checked,
        } = choice;
        let a = self.pool.active.get_mut(&uid).ok_or(Error::Inactive)?;
        if a.item.outgoing || a.item.stage != Stage::Waiting {
            return Err(Error::Inactive);
        }
        if let Some((attempt, exists)) = checked {
            if !a
                .accept_token
                .as_ref()
                .is_some_and(|active| Arc::ptr_eq(active, &attempt))
            {
                return Err(Error::Inactive);
            }
            if exists {
                return self
                    .cancel_with_detail(&uid, Some("已跳过同名项目".into()))
                    .await;
            }
        }
        // Publishing with Conflict::Skip still uses the no-overwrite operation.
        a.conflict = policy;
        self.start_download(uid, dir, name)
    }
}
