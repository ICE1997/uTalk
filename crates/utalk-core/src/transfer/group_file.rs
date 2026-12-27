//! Only Handle prepares group files. The actor assigns per-member identifiers
//! and routes; no filesystem lookup, image hashing or reopening is needed there.
#[cfg(test)]
mod tests;
use super::{Source, Upload};
use crate::{Error, Result, nwt_streams};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::Arc,
};
use utalk_protocol::FileMeta;
use uuid::Uuid;

#[derive(Clone)]
pub(crate) struct GroupFile(Arc<Prepared>);

struct Prepared {
    path: PathBuf,
    meta: FileMeta,
    file: Upload,
    digest: Option<[u8; 16]>,
}

impl GroupFile {
    pub(crate) fn path(&self) -> &Path {
        &self.0.path
    }

    pub(crate) fn image(&self) -> bool {
        self.0.meta.image
    }

    pub(super) fn image_digest(&self) -> Result<[u8; 16]> {
        self.0.digest.ok_or(Error::File)
    }

    pub(crate) fn for_member(&self) -> Source<Upload> {
        let mut meta = self.0.meta.clone();
        meta.id = Uuid::new_v4().as_fields().0 & 0x7fff_ffff;
        Source {
            uid: Uuid::new_v4(),
            file: self.0.file.clone(),
            meta,
            path: self.0.path.clone(),
        }
    }
}

/// The cache is scoped to one command, never shared across grants or retries.
/// Even duplicate pictures in a single document are read just once.
pub(crate) struct GroupFiles {
    classic: bool,
    reviewed: bool,
    images: HashMap<PathBuf, GroupFile>,
}

impl GroupFiles {
    pub(crate) fn new(classic: bool, reviewed: bool) -> Self {
        Self {
            classic,
            reviewed,
            images: HashMap::new(),
        }
    }

    pub(crate) async fn prepare(&mut self, path: PathBuf, image: bool) -> Result<GroupFile> {
        if image && let Some(held) = self.images.get(&path) {
            return Ok(held.clone());
        }
        let mut source = if self.reviewed {
            Source::open_reviewed(path, image).await?
        } else {
            Source::open(path, image).await?
        };
        let modified = source.file.metadata().await?.modified()?;
        let size = source.meta.size;
        let (file, digest) = if self.classic && image {
            // A digest is sent before the first pull. Always serve those exact
            // bytes, even if an editor subsequently overwrites the original.
            let (snapshot, digest) = nwt_streams::snapshot_image(&mut source.file, size).await?;
            let current = source.file.metadata().await?;
            if current.len() != size || current.modified()? != modified {
                return Err(Error::File);
            }
            (Upload::from(snapshot), Some(digest))
        } else {
            (Upload::pinned(source.file, size, modified), None)
        };
        let prepared = GroupFile(Arc::new(Prepared {
            path: source.path,
            meta: source.meta,
            file,
            digest,
        }));
        if image {
            self.images
                .insert(prepared.0.path.clone(), prepared.clone());
        }
        Ok(prepared)
    }
}
