//! Data protection is scoped to the signed-in Windows user. Bind each kind
//! of record to its own DPAPI optional entropy to avoid cross-use.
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
#[cfg(not(windows))]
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

#[cfg(all(test, windows))]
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
