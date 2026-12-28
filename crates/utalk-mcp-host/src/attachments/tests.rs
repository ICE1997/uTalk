use super::*;
use std::fs;

fn fixture() -> (tempfile::TempDir, Root) {
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().join("共享附件");
    fs::create_dir(&folder).unwrap();
    let root = Root::new(folder).unwrap();
    assert_eq!(root.name(), "共享附件");
    (dir, root)
}

#[tokio::test]
async fn path_syntax_devices_and_file_bounds_are_checked_on_the_desktop() {
    let (_dir, root) = fixture();
    for path in [
        r"C:\",
        r"C:temp",
        r"\\remote\share",
        r"\\?\C:\Users",
        r"\\.\C:\Users",
        r"relative",
        r"C:\..\Users",
    ] {
        assert!(Root::new(path.into()).is_err());
    }
    let real = root.path.join("private.txt");
    fs::write(&real, b"A").unwrap();
    for path in [
        "",
        r"\\host\share\private.txt",
        r"\private.txt",
        "/private.txt",
        "../private.txt",
        "a//b",
        r"a\\b",
        "./private.txt",
        r"foo\..\private.txt",
        "private.txt.",
        "private.txt ",
        "private.txt:$DATA",
        r"C:private.txt",
        "CON.txt",
        "Lpt¹.log",
        "NUL",
        "safe.exe\u{202e}gnp",
        "a\nb",
        &"文".repeat(513),
        real.to_str().unwrap(),
        "missing.txt",
    ] {
        let err = Attachment::inspect(Some(&root), path, "file").await.err();
        assert_eq!(err.as_deref(), Some(INVALID));
    }
    assert!(
        Attachment::inspect(Some(&root), "private.txt", "folder")
            .await
            .is_err()
    );
    let long = File::create(root.path.join("size.bin")).unwrap();
    drop(long);
    assert!(
        Attachment::inspect(Some(&root), "size.bin", "file")
            .await
            .is_err()
    );
    let long = fs::OpenOptions::new()
        .write(true)
        .open(root.path.join("size.bin"))
        .unwrap();
    long.set_len(FILE_LIMIT + 1).unwrap();
    drop(long);
    assert!(
        Attachment::inspect(Some(&root), "size.bin", "file")
            .await
            .is_err()
    );
}

#[tokio::test]
async fn local_file_mode_checks_the_full_path_and_revalidates_before_use() {
    let (_dir, root) = fixture();
    let source = root.path.join("单个文件 1.txt");
    fs::write(&source, b"sample").unwrap();
    let path = source.to_str().unwrap();
    for invalid in [
        "",
        "single.txt",
        r"\single.txt",
        r"C:single.txt",
        r"\\remote\share\single.txt",
        &format!(r"\\?\{path}"),
        &format!(r"\\.\{path}"),
        &format!("{path}:$DATA"),
        &format!(r"{}\.\单个文件 1.txt", root.path.display()),
        &format!(r"{}\..\已授权\单个文件 1.txt", root.path.display()),
        &format!(r"{}\\单个文件 1.txt", root.path.display()),
        root.path.to_str().unwrap(),
    ] {
        assert!(Attachment::inspect(None, invalid, "file").await.is_err());
    }
    let f = Attachment::inspect(None, &path.replace('\\', "/"), "file")
        .await
        .unwrap();
    assert_eq!(f.verified().await.unwrap().path(), source);
    let link = root.path.join("alias");
    fs::hard_link(&source, &link).unwrap();
    assert!(f.verified().await.is_err());
    assert!(Attachment::inspect(None, path, "file").await.is_err());
    fs::remove_file(link).unwrap();
    fs::write(&source, b"edited").unwrap();
    assert!(f.verified().await.is_err());
}

#[tokio::test]
async fn local_data_and_known_credentials_are_never_sent() {
    let (_dir, root) = fixture();
    for relative in [
        ".ssh/id_ed25519",
        ".aws/credentials",
        ".CoDeX/CONFIG.toml",
        ".codex/auth.json",
        ".codex/sessions/rollout.jsonl",
        "Claude/claude_desktop_config.json",
        ".claude.json",
        ".claude/settings.json",
        ".cursor/mcp.json",
        ".vscode/mcp.json",
        "Code/User/mcp.json",
        ".codeium/windsurf/mcp_config.json",
        "project/.mcp.json",
        "local.utalk.desktop/images/photo.png",
        "privacy.dat",
        ".env.development",
        "backup/history.sqlite3-wal",
        "mcp.dat",
        "device.key",
        "doc/client.pem",
        "shared/passwords.kdbx",
    ] {
        let path = root.path.join(relative);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, b"mock credential").unwrap();
        assert!(
            Attachment::inspect(None, path.to_str().unwrap(), "file")
                .await
                .is_err()
        );
        assert!(
            Attachment::inspect(Some(&root), relative, "file")
                .await
                .is_err()
        );
    }
}

#[tokio::test]
async fn hashed_content_guard_and_modified_time_are_independently_checked() {
    let (_dir, root) = fixture();
    let folder = root.path.join("资料");
    fs::create_dir(&folder).unwrap();
    let path = folder.join("测试.txt");
    fs::write(&path, b"before").unwrap();
    let file = Attachment::inspect(Some(&root), "资料/测试.txt", "file")
        .await
        .unwrap();
    assert_eq!(file.path(), path);
    assert_eq!(file.name, "测试.txt");
    assert_eq!(file.size, 6);
    assert_eq!(file.digest, <[u8; 32]>::from(Sha256::digest(b"before")));

    let guard = file.verified().await.unwrap();
    assert_eq!(guard.path(), path);
    assert_eq!(fs::read(guard.path()).unwrap(), b"before");
    // Windows share modes lock the file and its parents while verified.
    // macOS has no mandatory locks; the digest and stamp recheck cover it.
    #[cfg(windows)]
    {
        assert!(fs::OpenOptions::new().write(true).open(&path).is_err());
        assert!(fs::rename(&path, folder.join("renamed")).is_err());
        assert!(fs::rename(&folder, root.path.join("改名")).is_err());
    }
    drop(guard);
    let original = file.stamp.modified;
    let set_time = |at| {
        fs::OpenOptions::new()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(at)
            .unwrap()
    };
    set_time(original - std::time::Duration::from_secs(30));
    assert!(file.verified().await.is_err());
    set_time(original);
    // APFS moves the creation time back with an earlier modification time,
    // so a backdated file stays unverifiable on macOS. Start from a new draft.
    #[cfg(target_os = "macos")]
    let file = {
        assert!(file.verified().await.is_err());
        Attachment::inspect(Some(&root), "资料/测试.txt", "file")
            .await
            .unwrap()
    };
    #[cfg(target_os = "macos")]
    let original = file.stamp.modified;
    assert!(file.verified().await.is_ok());
    fs::write(&path, b"forged").unwrap();
    set_time(original);
    assert_eq!(fs::metadata(&path).unwrap().modified().unwrap(), original);
    assert!(file.verified().await.is_err());
}

#[tokio::test]
async fn parent_replacements_and_hard_links_do_not_inherit_authorization() {
    let (dir, root) = fixture();
    let nested = root.path.join("nested");
    fs::create_dir(&nested).unwrap();
    let path = nested.join("data");
    fs::write(&path, b"one").unwrap();
    let draft = Attachment::inspect(Some(&root), r"nested\data", "file")
        .await
        .unwrap();
    let moved = dir.path().join("moved");
    fs::rename(&nested, &moved).unwrap();
    fs::create_dir(&nested).unwrap();
    // Same file ID and bytes, but an ancestor has been substituted.
    fs::rename(moved.join("data"), &path).unwrap();
    assert!(draft.verified().await.is_err());
    let next = Attachment::inspect(Some(&root), r"nested\data", "file")
        .await
        .unwrap();
    let external = dir.path().join("outside");
    fs::hard_link(&path, &external).unwrap();
    assert!(next.verified().await.is_err());
    assert!(
        Attachment::inspect(Some(&root), r"nested\data", "file")
            .await
            .is_err()
    );
    fs::rename(&root.path, dir.path().join("old")).unwrap();
    fs::create_dir(&root.path).unwrap();
    fs::write(root.path.join("data"), b"new").unwrap();
    assert!(
        Attachment::inspect(Some(&root), "data", "file")
            .await
            .is_err()
    );
}

#[cfg(windows)]
#[tokio::test]
async fn junctions_cannot_authorize_or_redirect_an_attachment() {
    use std::{os::windows::process::CommandExt, process::Command};
    let (dir, root) = fixture();
    let outside = dir.path().join("other");
    fs::create_dir(&outside).unwrap();
    fs::write(outside.join("data"), b"only outside").unwrap();
    let linked = root.path.join("link");
    fs::create_dir(&linked).unwrap();
    fs::write(linked.join("data"), b"inside").unwrap();
    let draft = Attachment::inspect(Some(&root), "link/data", "file")
        .await
        .unwrap();
    fs::rename(&linked, root.path.join("original")).unwrap();
    // Junctions work without Developer Mode. Keep all command arguments literal.
    let shell = PathBuf::from(std::env::var_os("SystemRoot").unwrap()).join(r"System32\cmd.exe");
    let created = Command::new(shell)
        .current_dir(&root.path)
        .args(["/d", "/c", "mklink", "/j", "link", r"..\other"])
        .creation_flags(0x08000000)
        .output()
        .unwrap();
    assert!(created.status.success());
    assert_eq!(fs::read(linked.join("data")).unwrap(), b"only outside");
    assert!(
        Attachment::inspect(None, linked.join("data").to_str().unwrap(), "file")
            .await
            .is_err()
    );
    assert!(Root::new(linked).is_err());
    assert!(draft.verified().await.is_err());
    assert!(
        Attachment::inspect(Some(&root), "link/data", "file")
            .await
            .is_err()
    );
}

#[cfg(target_os = "macos")]
#[tokio::test]
async fn symlinks_cannot_authorize_or_redirect_an_attachment() {
    let (dir, root) = fixture();
    let outside = fs::canonicalize(dir.path()).unwrap().join("other");
    fs::create_dir(&outside).unwrap();
    fs::write(outside.join("data"), b"only outside").unwrap();
    let linked = root.path.join("link");
    fs::create_dir(&linked).unwrap();
    fs::write(linked.join("data"), b"inside").unwrap();
    let draft = Attachment::inspect(Some(&root), "link/data", "file")
        .await
        .unwrap();
    fs::rename(&linked, root.path.join("original")).unwrap();
    std::os::unix::fs::symlink("../other", &linked).unwrap();
    assert_eq!(fs::read(linked.join("data")).unwrap(), b"only outside");
    assert!(
        Attachment::inspect(None, linked.join("data").to_str().unwrap(), "file")
            .await
            .is_err()
    );
    assert!(Root::new(linked.clone()).is_err());
    assert!(draft.verified().await.is_err());
    assert!(
        Attachment::inspect(Some(&root), "link/data", "file")
            .await
            .is_err()
    );
    // A symlinked leaf is refused as well.
    std::os::unix::fs::symlink(outside.join("data"), root.path.join("leaf")).unwrap();
    assert!(
        Attachment::inspect(Some(&root), "leaf", "file")
            .await
            .is_err()
    );
}

#[tokio::test]
async fn only_bounded_verified_raster_images_can_be_sent() {
    let (_dir, root) = fixture();
    let mut png = include_bytes!("../../../../src-tauri/icons/icon.png").to_vec();
    let path = root.path.join("real.PNG");
    fs::write(&path, &png).unwrap();
    let a = Attachment::inspect(Some(&root), "real.PNG", "image")
        .await
        .unwrap();
    assert!(a.verified().await.is_ok());
    fs::write(root.path.join("mislabelled.jpg"), &png).unwrap();
    assert!(
        Attachment::inspect(Some(&root), "mislabelled.jpg", "image")
            .await
            .is_err()
    );
    png[16..20].copy_from_slice(&40000u32.to_be_bytes());
    fs::write(&path, png).unwrap();
    assert!(a.verified().await.is_err());
    assert!(
        Attachment::inspect(Some(&root), "real.PNG", "image")
            .await
            .is_err()
    );
    fs::write(&path, b"<svg></svg>").unwrap();
    assert!(
        Attachment::inspect(Some(&root), "real.PNG", "image")
            .await
            .is_err()
    );
}

#[tokio::test]
async fn files_naming_the_access_key_variable_are_never_sent() {
    let (_dir, root) = fixture();
    let utf16: Vec<u8> = "{\"env\":{\"UTALK_MCP_TOKEN\":\"x\"}}"
        .encode_utf16()
        .flat_map(|u| u.to_le_bytes())
        .collect();
    // Straddle the 256 KiB read chunk so the scan must carry state across reads.
    let mut split = vec![b' '; 256 * 1024 - 7];
    split.extend_from_slice(b"UTALK_MCP_TOKEN=abc");
    for (name, bytes) in [
        (
            "notes.json",
            br#"{"env":{"UTALK_MCP_TOKEN":"00"}}"#.to_vec(),
        ),
        ("utf16.json", utf16),
        ("large.txt", split),
    ] {
        fs::write(root.path.join(name), &bytes).unwrap();
        assert!(
            Attachment::inspect(Some(&root), name, "file")
                .await
                .is_err(),
            "{name}"
        );
    }
    fs::write(
        root.path.join("plain.json"),
        br#"{"env":{"UTALK_MCP":"1"}}"#,
    )
    .unwrap();
    assert!(
        Attachment::inspect(Some(&root), "plain.json", "file")
            .await
            .is_ok()
    );
}
