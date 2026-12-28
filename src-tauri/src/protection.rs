//! Data protection is scoped to the signed-in OS user: DPAPI on Windows, a
//! Keychain key on macOS. Bind each kind of record to its own purpose to
//! avoid cross-use.
use std::{
    io::{self, Write},
    path::Path,
};
use utalk_core::secure::Identity;
use zeroize::Zeroizing;

#[cfg(windows)]
pub fn crypt(input: &[u8], purpose: &[u8], seal: bool) -> io::Result<Zeroizing<Vec<u8>>> {
    use std::ptr::{null, null_mut};
    use windows_sys::Win32::{Foundation::LocalFree, Security::Cryptography::*};
    use zeroize::Zeroize;
    fn blob(data: &[u8]) -> io::Result<CRYPT_INTEGER_BLOB> {
        Ok(CRYPT_INTEGER_BLOB {
            cbData: data
                .len()
                .try_into()
                .map_err(|_| io::Error::other("数据过大"))?,
            pbData: data.as_ptr().cast_mut(),
        })
    }
    let source = blob(input)?;
    let domain = blob(purpose)?;
    let mut output = CRYPT_INTEGER_BLOB::default();
    // Both APIs borrow source/domain and allocate the result with LocalAlloc.
    unsafe {
        let ok = if seal {
            CryptProtectData(
                &source,
                null(),
                &domain,
                null(),
                null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
        } else {
            CryptUnprotectData(
                &source,
                null_mut(),
                &domain,
                null(),
                null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
        };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        if output.pbData.is_null() {
            return Err(io::Error::other("空的保护记录"));
        }
        let bytes = std::slice::from_raw_parts_mut(output.pbData, output.cbData as usize);
        let data = Zeroizing::new(bytes.to_vec());
        bytes.zeroize();
        LocalFree(output.pbData.cast());
        Ok(data)
    }
}
/// macOS has no per-user DPAPI. A random 256-bit key lives in the login
/// Keychain, which is unlocked with the macOS account. Each record is sealed
/// with AES-256-GCM and bound to its purpose as associated data, the same
/// separation DPAPI's optional entropy provides on Windows.
#[cfg(target_os = "macos")]
pub fn crypt(input: &[u8], purpose: &[u8], seal: bool) -> io::Result<Zeroizing<Vec<u8>>> {
    use aes_gcm::{
        Aes256Gcm, KeyInit,
        aead::{Aead, AeadCore, OsRng, Payload},
    };
    const VERSION: u8 = 1;
    const NONCE: usize = 12;
    let key = keychain::master()?;
    let cipher = Aes256Gcm::new_from_slice(&key[..]).map_err(io::Error::other)?;
    if seal {
        let nonce = Aes256Gcm::generate_nonce(&mut OsRng);
        let body = cipher
            .encrypt(
                &nonce,
                Payload {
                    msg: input,
                    aad: purpose,
                },
            )
            .map_err(|_| io::Error::other("无法加密本机记录"))?;
        let mut out = Zeroizing::new(Vec::with_capacity(1 + NONCE + body.len()));
        out.push(VERSION);
        out.extend_from_slice(&nonce);
        out.extend_from_slice(&body);
        Ok(out)
    } else {
        let (&version, rest) = input.split_first().ok_or(io::ErrorKind::InvalidData)?;
        if version != VERSION || rest.len() < NONCE + 16 {
            return Err(io::Error::other("无法识别的保护记录"));
        }
        let (nonce, body) = rest.split_at(NONCE);
        cipher
            .decrypt(
                nonce.into(),
                Payload {
                    msg: body,
                    aad: purpose,
                },
            )
            .map(Zeroizing::new)
            .map_err(|_| io::Error::other("保护记录已损坏，或不属于当前 macOS 账户"))
    }
}

/// Records in the data directory sealed with the per-user protection.
pub const SEALED: [&str; 4] = ["privacy.dat", "device.key", "echo.key", "mcp.dat"];

/// Run once at startup, before any record is read or written. On macOS this
/// loads the Keychain key, and creates one only for a data directory without
/// sealed records: a new key could never open the existing ones, and
/// creating it would make the loss permanent. DPAPI has no stored key.
pub fn prepare(dir: &Path) -> io::Result<()> {
    #[cfg(target_os = "macos")]
    {
        let mut existing = false;
        for name in SEALED {
            existing |= dir.join(name).try_exists()?;
        }
        keychain::allow_new(!existing);
        keychain::master()?;
    }
    #[cfg(not(target_os = "macos"))]
    let _ = dir;
    Ok(())
}

#[cfg(target_os = "macos")]
mod keychain {
    use std::{
        io,
        sync::{
            Mutex,
            atomic::{AtomicBool, Ordering},
        },
    };
    use zeroize::Zeroizing;

    type Key = Zeroizing<[u8; 32]>;
    // Read once per process. Creating the item is serialized so two first
    // uses can never store different keys.
    static KEY: Mutex<Option<Key>> = Mutex::new(None);
    // Off until startup has confirmed that no sealed record exists.
    static ALLOW_NEW: AtomicBool = AtomicBool::new(false);

    pub(super) fn allow_new(allowed: bool) {
        ALLOW_NEW.store(allowed, Ordering::SeqCst);
    }

    pub(super) fn master() -> io::Result<Key> {
        let mut slot = KEY.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(key) = slot.as_ref() {
            return Ok(key.clone());
        }
        let key = load()?;
        *slot = Some(key.clone());
        Ok(key)
    }

    // Tests must never prompt for or write to the user's login Keychain.
    #[cfg(test)]
    fn load() -> io::Result<Key> {
        let mut key = Zeroizing::new([0u8; 32]);
        rand_core::RngCore::fill_bytes(&mut rand_core::OsRng, &mut key[..]);
        Ok(key)
    }

    #[cfg(not(test))]
    fn load() -> io::Result<Key> {
        use security_framework::passwords::{get_generic_password, set_generic_password};
        const SERVICE: &str = "local.utalk.desktop";
        const ACCOUNT: &str = "data-protection-v1";
        // errSecItemNotFound
        const NOT_FOUND: i32 = -25300;
        let unavailable = |e: security_framework::base::Error| {
            io::Error::other(format!("无法读取 macOS 钥匙串。{e}"))
        };
        let stored = match get_generic_password(SERVICE, ACCOUNT) {
            Ok(bytes) => Some(Zeroizing::new(bytes)),
            Err(e) if e.code() == NOT_FOUND => None,
            Err(e) => return Err(unavailable(e)),
        };
        let mut key = Zeroizing::new([0u8; 32]);
        match stored {
            Some(bytes) if bytes.len() == 32 => key.copy_from_slice(&bytes),
            // Never replace a damaged key: that would orphan every sealed record.
            Some(_) => return Err(io::Error::other("钥匙串中的 uTalk 密钥已损坏")),
            // Never create a key that could not open the records already on disk.
            None if !ALLOW_NEW.load(Ordering::SeqCst) => {
                return Err(io::Error::new(
                    io::ErrorKind::NotFound,
                    "macOS 钥匙串中找不到 uTalk 的数据保护密钥，现有加密数据无法解密。\
                     如果刚迁移到新 Mac 或恢复过钥匙串，请先恢复原钥匙串项目\
                     “local.utalk.desktop”",
                ));
            }
            None => {
                rand_core::RngCore::fill_bytes(&mut rand_core::OsRng, &mut key[..]);
                set_generic_password(SERVICE, ACCOUNT, &key[..]).map_err(unavailable)?;
            }
        }
        Ok(key)
    }
}

#[cfg(not(any(windows, target_os = "macos")))]
pub fn crypt(_: &[u8], _: &[u8], _: bool) -> io::Result<Zeroizing<Vec<u8>>> {
    Err(io::Error::other("此构建缺少系统密钥保护，无法开启桌面会话"))
}
pub fn save(path: &Path, bytes: &[u8], replace: bool) -> io::Result<()> {
    let mut file =
        tempfile::NamedTempFile::new_in(path.parent().ok_or(io::ErrorKind::InvalidInput)?)?;
    file.write_all(bytes)?;
    file.as_file().sync_all()?;
    if replace {
        file.persist(path)?;
    } else {
        file.persist_noclobber(path)?;
    }
    Ok(())
}
pub fn identity(dir: &Path, name: &str) -> io::Result<Identity> {
    let path = dir.join(name);
    if path.try_exists()? {
        return Identity::load(&crypt(&std::fs::read(path)?, name.as_bytes(), false)?);
    }
    let id = Identity::generate()?;
    save(
        &path,
        &crypt(id.for_storage(), name.as_bytes(), true)?,
        false,
    )?;
    Ok(id)
}

#[cfg(all(test, any(windows, target_os = "macos")))]
mod tests {
    use super::*;
    #[test]
    fn identity_survives_reopen_and_never_resets_on_damage() {
        let dir = tempfile::tempdir().unwrap();
        let key = identity(dir.path(), "device").unwrap();
        assert_eq!(
            identity(dir.path(), "device").unwrap().fingerprint(),
            key.fingerprint()
        );
        let path = dir.path().join("device");
        let data = std::fs::read(&path).unwrap();
        assert!(!data.windows(32).any(|b| b == &key.for_storage()[..32]));
        assert!(crypt(&data, b"backup", false).is_err());
        std::fs::write(&path, b"corrupt").unwrap();
        assert!(identity(dir.path(), "device").is_err());
    }
}
