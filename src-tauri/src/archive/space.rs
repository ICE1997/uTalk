//! Space checks are estimates. Atomic publication and the restore transaction
//! remain responsible for a full disk or media removal after this preflight.
use std::{io, path::Path};
use utalk_storage::ArchiveManifest;

const MIB: u64 = 1024 * 1024;

#[cfg(windows)]
pub(super) fn available(dir: &Path) -> io::Result<u64> {
    use std::{os::windows::ffi::OsStrExt, ptr::null_mut};
    use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
    let path: Vec<u16> = dir.as_os_str().encode_wide().chain(Some(0)).collect();
    let mut free = 0;
    // Query the caller's quota, not the machine-wide free space.
    if unsafe { GetDiskFreeSpaceExW(path.as_ptr(), &mut free, null_mut(), null_mut()) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(free)
}

/// Blocks available to an unprivileged user, as GetDiskFreeSpaceExW reports
/// the caller's quota rather than the volume total.
#[cfg(target_os = "macos")]
pub(super) fn available(dir: &Path) -> io::Result<u64> {
    use std::{ffi::CString, mem::MaybeUninit, os::unix::ffi::OsStrExt};
    let path = CString::new(dir.as_os_str().as_bytes()).map_err(io::Error::other)?;
    let mut stat = MaybeUninit::<libc::statvfs>::uninit();
    // SAFETY: a NUL-terminated path and writable storage for one statvfs.
    if unsafe { libc::statvfs(path.as_ptr(), stat.as_mut_ptr()) } != 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: statvfs succeeded and initialized the structure.
    let stat = unsafe { stat.assume_init() };
    Ok(u64::from(stat.f_bavail).saturating_mul(stat.f_frsize))
}

#[cfg(not(any(windows, target_os = "macos")))]
pub(super) fn available(_: &Path) -> io::Result<u64> {
    Err(io::Error::other("此构建不支持本机备份"))
}

fn require(location: &str, free: u64, needed: u64) -> io::Result<()> {
    if free < needed {
        return Err(io::Error::other(format!(
            "{location}磁盘空间不足，预计需要 {} MiB，当前可用 {} MiB",
            needed.div_ceil(MIB),
            free / MIB,
        )));
    }
    Ok(())
}

pub(super) fn output(header: &ArchiveManifest, free: u64) -> io::Result<()> {
    // DPAPI metadata per block, length prefixes and the manifest.
    let reserve = header
        .block_count()
        .saturating_mul(1024)
        .saturating_add(MIB);
    require("备份目录", free, header.bytes().saturating_add(reserve))
}

pub(super) fn restore(dir: &Path, bytes: u64, free: u64) -> io::Result<()> {
    let size = |name: &str| match dir.join(name).metadata() {
        Ok(meta) => Ok(meta.len()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(0),
        Err(e) => Err(e),
    };
    // Replacing a large current history with a small one can still grow the
    // WAL significantly. The rebuilt search index makes the restored database
    // 3.4 (Chinese) to 5.2 (ASCII) times the archive, and at commit the WAL
    // and the database each hold a full copy (measured by
    // large_history_round_trip: a 235 MiB archive peaked at 1379 MiB).
    let current = size("history.sqlite3")?.saturating_add(size("history.sqlite3-wal")?);
    let needed = current
        .saturating_add(bytes.saturating_mul(10))
        .saturating_add(MIB);
    require("聊天记录所在", free, needed)
}
