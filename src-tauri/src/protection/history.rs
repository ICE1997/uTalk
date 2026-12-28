//! The chat history is an SQLCipher database. Its random key is sealed with
//! the per-user protection next to it, exactly like `device.key`, so the
//! file is only readable by the same OS account (and, on macOS, with the
//! same Keychain item).
//!
//! The key is never replaced: a missing or unreadable key next to an
//! encrypted database stops startup with an explanation and leaves every
//! file untouched.
use super::{Protection, save};
use std::{io, path::Path};
use utalk_storage::{Format, History, Key, cipher};
use zeroize::Zeroizing;

pub const DATABASE: &str = "history.sqlite3";
/// Sealed like the records in [`super::SEALED`], but not listed there: moving
/// it away loses the history, which is not what that list's advice offers.
pub const KEY: &str = "history.key";

/// Open (creating, or converting from plaintext) the history in `dir`.
/// Errors are complete messages for the startup dialog.
pub async fn open(dir: &Path, protection: &Protection) -> Result<History, String> {
    let path = dir.join(DATABASE);
    let format =
        cipher::format(&path).map_err(|e| format!("无法读取聊天记录（{DATABASE}）。{e}"))?;
    let key = key(dir, protection, format)?;
    History::open_encrypted(&path, &key)
        .await
        .map_err(|e| match e {
            utalk_storage::Error::Key => format!(
                "聊天记录（{DATABASE}）无法用 {KEY} 解密：密钥与数据库不匹配，或数据库文件已损坏。\
                 uTalk 没有改动这些文件。\n\n\
                 若在其他位置留有这两个文件的备份，请成对放回后重新打开。"
            ),
            e => format!(
                "无法打开聊天记录（{DATABASE}）。{e}\n请确认磁盘空间充足，且没有其他程序占用该文件。"
            ),
        })
}

/// Unseal the stored key, or create one when nothing encrypted depends on
/// it yet. A new key is written durably before the database uses it.
fn key(dir: &Path, protection: &Protection, format: Format) -> Result<Key, String> {
    let file = dir.join(KEY);
    let sealed = match std::fs::read(&file) {
        Ok(sealed) => Some(sealed),
        Err(e) if e.kind() == io::ErrorKind::NotFound => None,
        Err(e) => return Err(format!("无法读取聊天记录密钥（{KEY}）。{e}")),
    };
    let Some(sealed) = sealed else {
        if format == Format::Encrypted {
            return Err(format!(
                "聊天记录（{DATABASE}）已加密，但数据文件夹中找不到它的密钥 {KEY}，无法打开。\
                 uTalk 不会新建密钥，也不会覆盖聊天记录。\n\n\
                 若移动或删除过 {KEY}，请放回原处后重新打开。若确认无法找回，\
                 可退出 uTalk 并将 {DATABASE} 移到其他位置，uTalk 会创建新的空聊天记录。"
            ));
        }
        return create(&file, protection)
            .map_err(|e| format!("无法创建聊天记录密钥（{KEY}）。{e}"));
    };
    protection
        .crypt(&sealed, KEY.as_bytes(), false)
        .and_then(|bytes| Key::from_slice(&bytes).ok_or_else(|| io::Error::other("密钥长度不正确")))
        .map_err(|e| unreadable(e, format))
}

fn create(file: &Path, protection: &Protection) -> io::Result<Key> {
    let mut bytes = Zeroizing::new([0u8; Key::LEN]);
    rand_core::RngCore::fill_bytes(&mut rand_core::OsRng, &mut bytes[..]);
    // Never replaces a file: one appearing meanwhile wins and this fails.
    save(
        file,
        &protection.crypt(&bytes[..], KEY.as_bytes(), true)?,
        false,
    )?;
    Key::from_slice(&bytes[..]).ok_or_else(|| io::Error::other("密钥长度不正确"))
}

fn unreadable(e: io::Error, format: Format) -> String {
    let advice = if format == Format::Encrypted {
        format!(
            "请使用创建它的系统账户登录{}后重新打开。uTalk 不会新建密钥，也不会改动聊天记录。\
             若确认无法恢复，可退出 uTalk，将 {KEY} 与 {DATABASE} 一并移到其他位置，\
             uTalk 会创建新的空聊天记录。",
            if cfg!(target_os = "macos") {
                "，并确认钥匙串项目“local.utalk.desktop”完好"
            } else {
                ""
            }
        )
    } else {
        format!(
            "聊天记录尚未加密。可退出 uTalk，将 {KEY} 移到其他位置后重新打开，\
             uTalk 会生成新密钥并加密现有聊天记录。"
        )
    };
    format!("无法解密聊天记录密钥（{KEY}）。{e}\n\n{advice}")
}

#[cfg(all(test, any(windows, target_os = "macos")))]
mod tests {
    use super::*;

    fn open(dir: &Path) -> Result<History, String> {
        let protection = Protection::prepare(dir).unwrap();
        tauri::async_runtime::block_on(super::open(dir, &protection))
    }

    fn close(db: History) {
        tauri::async_runtime::block_on(db.close());
    }

    type Files = Vec<(std::ffi::OsString, Vec<u8>)>;

    fn read_all(dir: &Path) -> std::io::Result<Files> {
        let mut files = std::fs::read_dir(dir)?
            .map(|e| {
                let e = e?;
                Ok((e.file_name(), std::fs::read(e.path())?))
            })
            .collect::<std::io::Result<Files>>()?;
        files.sort();
        Ok(files)
    }

    /// The directory once SQLite's handles are gone. A pool, or a connection
    /// dropped by a failed open, closes its files on a worker thread; on a
    /// busy Windows host a file can stay locked or a WAL can still go away
    /// a moment later. Wait for two equal, readable reads in a row.
    fn snapshot(dir: &Path) -> Files {
        let mut last = None;
        for _ in 0..50 {
            if let Ok(now) = read_all(dir) {
                if last.as_ref() == Some(&now) {
                    return now;
                }
                last = Some(now);
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        panic!("files in {} kept changing", dir.display());
    }

    #[test]
    fn creates_a_sealed_key_and_an_encrypted_database() {
        let dir = tempfile::tempdir().unwrap();
        close(open(dir.path()).unwrap());
        let sealed = std::fs::read(dir.path().join(KEY)).unwrap();
        assert!(sealed.len() > Key::LEN, "the key file is sealed, not raw");
        assert_eq!(
            cipher::format(&dir.path().join(DATABASE)).unwrap(),
            Format::Encrypted
        );
        // Reopening unseals the same key.
        close(open(dir.path()).unwrap());
        assert_eq!(std::fs::read(dir.path().join(KEY)).unwrap(), sealed);
    }

    #[test]
    fn converts_an_existing_plaintext_history() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(DATABASE);
        close(tauri::async_runtime::block_on(History::open(&path)).unwrap());
        assert_eq!(cipher::format(&path).unwrap(), Format::Plaintext);
        close(open(dir.path()).unwrap());
        assert_eq!(cipher::format(&path).unwrap(), Format::Encrypted);
        assert!(dir.path().join(KEY).exists());
    }

    #[test]
    fn a_missing_key_never_replaces_an_encrypted_history() {
        let dir = tempfile::tempdir().unwrap();
        close(open(dir.path()).unwrap());
        std::fs::rename(dir.path().join(KEY), dir.path().join("moved.key")).unwrap();
        let before = snapshot(dir.path());
        let error = open(dir.path()).err().expect("must refuse");
        assert!(error.contains(KEY), "{error}");
        assert_eq!(snapshot(dir.path()), before, "nothing created or changed");
    }

    #[test]
    fn a_damaged_or_foreign_key_is_refused_without_changes() {
        let dir = tempfile::tempdir().unwrap();
        close(open(dir.path()).unwrap());
        let key = dir.path().join(KEY);
        std::fs::write(&key, b"corrupt").unwrap();
        let before = snapshot(dir.path());
        let error = open(dir.path()).err().expect("must refuse");
        assert!(error.contains("无法解密聊天记录密钥"), "{error}");
        assert_eq!(snapshot(dir.path()), before);

        // A validly sealed key that belongs to another database.
        let protection = Protection::prepare(dir.path()).unwrap();
        let other = protection.crypt(&[9; 32], KEY.as_bytes(), true).unwrap();
        std::fs::write(&key, &other[..]).unwrap();
        let before = snapshot(dir.path());
        let error = open(dir.path()).err().expect("must refuse");
        assert!(error.contains("不匹配"), "{error}");
        assert_eq!(snapshot(dir.path()), before);
    }
}
