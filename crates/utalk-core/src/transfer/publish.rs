//! Make a finished download visible under its final name.
use super::Conflict;
use std::{io, path::PathBuf};
use tempfile::TempPath;

pub(crate) fn publish(mut tmp: TempPath, name: &str, conflict: Conflict) -> io::Result<PathBuf> {
    let plain = tmp.with_file_name(name);
    match conflict {
        Conflict::Skip => {
            tmp.persist_noclobber(&plain).map_err(|e| e.error)?;
            return Ok(plain);
        }
        Conflict::Replace { len, modified } => {
            let m = std::fs::symlink_metadata(&plain)?;
            if !m.is_file() || m.len() != len || m.modified()? != modified {
                return Err(io::Error::other("目标文件已变化，已停止覆盖"));
            }
            tmp.persist(&plain).map_err(|e| e.error)?;
            return Ok(plain);
        }
        Conflict::Rename => {}
    }
    let stem = plain.file_stem().unwrap_or_default().to_string_lossy();
    let suffix = plain
        .extension()
        .map(|e| format!(".{}", e.to_string_lossy()))
        .unwrap_or_default();
    for n in 0..1000 {
        let path = if n == 0 {
            plain.clone()
        } else {
            plain.with_file_name(format!("{stem} ({n}){suffix}"))
        };
        match tmp.persist_noclobber(&path) {
            Ok(()) => return Ok(path),
            Err(e) if e.error.kind() == io::ErrorKind::AlreadyExists => tmp = e.path,
            Err(e) => return Err(e.error),
        }
    }
    Err(io::Error::other("重名文件过多"))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn overwrite_requires_unchanged_regular_target() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("file");
        std::fs::write(&target, b"old").unwrap();
        let make = || {
            let file = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
            std::fs::write(file.path(), b"new").unwrap();
            file.into_temp_path()
        };
        let policy = || {
            let m = target.metadata().unwrap();
            Conflict::Replace {
                len: m.len(),
                modified: m.modified().unwrap(),
            }
        };
        assert!(publish(make(), "file", Conflict::Skip).is_err());
        let before = policy();
        std::fs::write(&target, b"changed").unwrap();
        assert!(publish(make(), "file", before).is_err());
        assert_eq!(std::fs::read(&target).unwrap(), b"changed");
        assert_eq!(publish(make(), "file", policy()).unwrap(), target);
        assert_eq!(std::fs::read(&target).unwrap(), b"new");
    }
}
