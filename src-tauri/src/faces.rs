//! 内网通 built-in faces. The artwork belongs to 内网通 and is never shipped:
//! it is copied at runtime from a local install (or a folder the user picks)
//! into `<app data>/classic-faces`, stored by MD5, and served as data URLs.
use crate::dialogs;
use crate::error::{CommandError, CommandResult};
use base64::{Engine, engine::general_purpose::STANDARD};
use md5::{Digest, Md5};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::RwLock;
use tauri::{AppHandle, Emitter, Manager, State};
use utalk_domain::faces::is_digest;

const INDEX: &str = "index.json";
const TABLE: &str = "Emotion.xml";
const MAX_FACES: usize = 512;
const MAX_FILE: u64 = 512 * 1024;
const MAX_TABLE: u64 = 1024 * 1024;
/// Written when an automatic import succeeded or the user removed the set.
const AUTO_MARKER: &str = "classic-faces.auto";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(rename = "ClassicFace"))]
pub struct Face {
    /// Tips, such as 微笑.
    pub name: String,
    pub id: u32,
    pub index: u32,
    /// MD5 of the animated image; what uTalk sends.
    pub image: String,
    /// MD5 of the still thumbnail.
    pub thumb: String,
    /// The `Image` file name, such as 101.gif: what 内网通 sends.
    #[serde(default)]
    pub file: String,
}

#[derive(Debug, Clone, Default, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(rename = "ClassicFaces"))]
pub struct Faces {
    pub faces: Vec<Face>,
}

pub struct Library {
    dir: PathBuf,
    faces: RwLock<Vec<Face>>,
    /// An index from before file names were kept: import again once.
    stale: bool,
}

fn publish_names(faces: &[Face]) {
    let mut names = HashMap::new();
    for f in faces {
        names.insert(f.image.clone(), f.name.clone());
        names
            .entry(f.thumb.clone())
            .or_insert_with(|| f.name.clone());
    }
    utalk_domain::faces::set_names(names);
    utalk_domain::faces::set_ids(
        faces
            .iter()
            .filter(|f| f.id != 0)
            .map(|f| (f.id, f.image.clone()))
            .collect(),
    );
    utalk_domain::faces::set_files(
        faces
            .iter()
            .map(|f| (f.image.clone(), f.file.clone()))
            .collect(),
    );
}

fn valid_index(faces: &[Face], dir: &Path) -> bool {
    faces.len() <= MAX_FACES
        && faces.iter().all(|f| {
            is_digest(&f.image)
                && is_digest(&f.thumb)
                && file_name(&f.file).is_some()
                && stored(dir, &f.image).is_some()
                && stored(dir, &f.thumb).is_some()
        })
}

/// The stored file for a digest, if any.
fn stored(dir: &Path, digest: &str) -> Option<(PathBuf, &'static str)> {
    ["gif", "png"].into_iter().find_map(|ext| {
        let path = dir.join(format!("{digest}.{ext}"));
        path.is_file().then_some((path, ext))
    })
}

impl Library {
    pub fn open(dir: PathBuf) -> Self {
        let index = std::fs::read(dir.join(INDEX))
            .ok()
            .and_then(|data| serde_json::from_slice::<Vec<Face>>(&data).ok());
        let stale = index
            .as_ref()
            .is_some_and(|faces| faces.iter().any(|f| f.file.is_empty()));
        let faces = index
            .filter(|faces| valid_index(faces, &dir))
            .unwrap_or_default();
        publish_names(&faces);
        Self {
            dir,
            faces: RwLock::new(faces),
            stale,
        }
    }

    pub fn status(&self) -> Faces {
        Faces {
            faces: self.faces.read().unwrap().clone(),
        }
    }

    fn set(&self, faces: Vec<Face>) {
        publish_names(&faces);
        *self.faces.write().unwrap() = faces;
    }

    /// Replace the set with the faces in `source`: an `Emotion` folder or the
    /// 内网通 folder that contains one.
    pub fn import(&self, source: &Path) -> Result<Faces, String> {
        let folder = locate(source).ok_or("未找到内网通表情（Emotion.xml）")?;
        let entries = read_table(&folder.join(TABLE))?;
        let staging = self.dir.with_extension("new");
        let _ = std::fs::remove_dir_all(&staging);
        std::fs::create_dir_all(&staging).map_err(|e| format!("无法保存表情。{e}"))?;
        let result = copy_faces(&folder, &entries, &staging);
        let faces = match result {
            Ok(faces) if !faces.is_empty() => faces,
            Ok(_) => {
                let _ = std::fs::remove_dir_all(&staging);
                return Err("没有可导入的表情".into());
            }
            Err(e) => {
                let _ = std::fs::remove_dir_all(&staging);
                return Err(e);
            }
        };
        let index = serde_json::to_vec(&faces).map_err(|e| e.to_string())?;
        std::fs::write(staging.join(INDEX), index).map_err(|e| format!("无法保存表情。{e}"))?;
        let _ = std::fs::remove_dir_all(&self.dir);
        std::fs::rename(&staging, &self.dir).map_err(|e| format!("无法保存表情。{e}"))?;
        self.set(faces);
        Ok(self.status())
    }

    pub fn remove(&self) -> Result<(), String> {
        match std::fs::remove_dir_all(&self.dir) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(format!("无法移除表情。{e}")),
        }
        self.set(vec![]);
        Ok(())
    }

    pub fn image(&self, digest: &str) -> Option<String> {
        if !is_digest(digest)
            || !self
                .faces
                .read()
                .unwrap()
                .iter()
                .any(|f| f.image == digest || f.thumb == digest)
        {
            return None;
        }
        let (path, ext) = stored(&self.dir, digest)?;
        let data = std::fs::read(path).ok()?;
        Some(format!("data:image/{ext};base64,{}", STANDARD.encode(data)))
    }
}

fn locate(source: &Path) -> Option<PathBuf> {
    [source.to_path_buf(), source.join("Emotion")]
        .into_iter()
        .find(|dir| dir.join(TABLE).is_file())
}

#[derive(Debug, PartialEq)]
struct Entry {
    name: String,
    id: u32,
    index: u32,
    image: String,
    thumb: String,
}

/// A bare file name in the Emotion folder with an image extension.
fn file_name(name: &str) -> Option<String> {
    let lower = name.to_ascii_lowercase();
    (!name.is_empty()
        && name.len() <= 64
        && !name.starts_with('.')
        && !name.contains(['/', '\\', ':', '\0'])
        && (lower.ends_with(".gif") || lower.ends_with(".png")))
    .then(|| name.to_owned())
}

fn tips(name: Option<&str>) -> String {
    let name: String = name
        .unwrap_or_default()
        .trim()
        .chars()
        .filter(|c| !c.is_control() && !matches!(c, '[' | ']'))
        .take(16)
        .collect();
    if name.is_empty() {
        "表情".into()
    } else {
        name
    }
}

fn read_table(path: &Path) -> Result<Vec<Entry>, String> {
    let meta = std::fs::metadata(path).map_err(|e| format!("无法读取 {TABLE}。{e}"))?;
    if meta.len() > MAX_TABLE {
        return Err(format!("{TABLE} 过大"));
    }
    let data = std::fs::read(path).map_err(|e| format!("无法读取 {TABLE}。{e}"))?;
    let text = String::from_utf8(data).map_err(|_| format!("{TABLE} 不是 UTF-8"))?;
    let text = text.trim_start_matches('\u{feff}');
    let doc = roxmltree::Document::parse(text).map_err(|_| format!("{TABLE} 格式无效"))?;
    let number = |n: roxmltree::Node, k| n.attribute(k).and_then(|v| v.trim().parse().ok());
    Ok(doc
        .descendants()
        .filter(|n| n.has_tag_name("Emotion"))
        .filter_map(|n| {
            let image = file_name(n.attribute("Image")?)?;
            let thumb = n
                .attribute("Thumb")
                .and_then(file_name)
                .unwrap_or_else(|| image.clone());
            Some(Entry {
                name: tips(n.attribute("Tips")),
                id: number(n, "Id").unwrap_or(0),
                index: number(n, "Index").unwrap_or(0),
                image,
                thumb,
            })
        })
        .take(MAX_FACES * 2)
        .collect())
}

/// Read one image file; GIF or PNG by signature, within the size limit.
fn read_image(path: &Path) -> Option<(String, Vec<u8>, &'static str)> {
    let meta = std::fs::symlink_metadata(path).ok()?;
    if !meta.is_file() || meta.len() > MAX_FILE {
        return None;
    }
    let data = std::fs::read(path).ok()?;
    let ext = if data.starts_with(b"GIF87a") || data.starts_with(b"GIF89a") {
        "gif"
    } else if data.starts_with(b"\x89PNG\r\n\x1a\n") {
        "png"
    } else {
        return None;
    };
    Some((hex(&Md5::digest(&data)), data, ext))
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn copy_faces(folder: &Path, entries: &[Entry], to: &Path) -> Result<Vec<Face>, String> {
    let mut faces = vec![];
    let mut seen = HashSet::new();
    let mut written = HashSet::new();
    let mut save = |digest: &str, data: &[u8], ext: &str| -> Result<(), String> {
        if written.insert(digest.to_owned()) {
            std::fs::write(to.join(format!("{digest}.{ext}")), data)
                .map_err(|e| format!("无法保存表情。{e}"))?;
        }
        Ok(())
    };
    for entry in entries {
        if faces.len() == MAX_FACES {
            break;
        }
        let Some((image, data, ext)) = read_image(&folder.join(&entry.image)) else {
            continue;
        };
        if !seen.insert(image.clone()) {
            continue;
        }
        save(&image, &data, ext)?;
        let thumb = match read_image(&folder.join(&entry.thumb)) {
            Some((thumb, data, ext)) => {
                save(&thumb, &data, ext)?;
                thumb
            }
            None => image.clone(),
        };
        faces.push(Face {
            name: entry.name.clone(),
            id: entry.id,
            index: entry.index,
            image,
            thumb,
            file: entry.image.clone(),
        });
    }
    Ok(faces)
}

/// Folders that may hold a local 内网通 install or a copy of its faces.
fn candidates(app: &AppHandle) -> Vec<PathBuf> {
    let mut list = vec![];
    // A copy of the Emotion folder placed here is picked up on any platform.
    if let Ok(data) = app.path().data_dir() {
        list.push(data.join("uTalk-nwt-emotion"));
    }
    #[cfg(windows)]
    list.extend(windows::installs());
    list
}

#[cfg(windows)]
mod windows {
    use std::path::{Path, PathBuf};
    use winreg::{RegKey, enums::*};

    const UNINSTALL: [&str; 2] = [
        r"Software\Microsoft\Windows\CurrentVersion\Uninstall",
        r"Software\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall",
    ];

    /// The folder of the `.exe` in a DisplayIcon or UninstallString value.
    fn folder_of(value: &str) -> Option<PathBuf> {
        let end = value.to_ascii_lowercase().find(".exe")? + 4;
        let exe = Path::new(value[..end].trim().trim_start_matches('"'));
        exe.parent().map(Path::to_path_buf)
    }

    pub fn installs() -> Vec<PathBuf> {
        let mut list = vec![];
        for root in [HKEY_LOCAL_MACHINE, HKEY_CURRENT_USER] {
            for key in UNINSTALL {
                let Ok(apps) = RegKey::predef(root).open_subkey_with_flags(key, KEY_READ) else {
                    continue;
                };
                for name in apps.enum_keys().flatten() {
                    let Ok(app) = apps.open_subkey_with_flags(&name, KEY_READ) else {
                        continue;
                    };
                    let display: String = app.get_value("DisplayName").unwrap_or_default();
                    if !(display.contains("内网通")
                        || display.to_ascii_lowercase().contains("shiyeline")
                        || name.to_ascii_lowercase().contains("shiyeline"))
                    {
                        continue;
                    }
                    if let Ok(dir) = app.get_value::<String, _>("InstallLocation")
                        && !dir.trim().is_empty()
                    {
                        list.push(PathBuf::from(dir.trim().trim_matches('"')));
                    }
                    for value in ["DisplayIcon", "UninstallString"] {
                        if let Ok(v) = app.get_value::<String, _>(value)
                            && let Some(dir) = folder_of(&v)
                        {
                            list.push(dir);
                        }
                    }
                }
            }
        }
        for drive in ["C", "D", "E"] {
            for dir in [
                r"Program Files (x86)\ShiYeLine",
                r"Program Files\ShiYeLine",
                r"ShiYeLine",
                r"Program Files (x86)\内网通",
                r"Program Files\内网通",
                r"内网通",
            ] {
                list.push(PathBuf::from(format!(r"{drive}:\{dir}")));
            }
        }
        list
    }
}

/// Import once from a local install when nothing is imported yet.
pub fn auto_import(app: &AppHandle) {
    let app = app.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let Ok(data) = app.path().app_local_data_dir() else {
            return;
        };
        let marker = data.join(AUTO_MARKER);
        let library = app.state::<Library>();
        if (marker.exists() && !library.stale) || !library.status().faces.is_empty() {
            return;
        }
        for dir in candidates(&app) {
            if locate(&dir).is_some() && library.import(&dir).is_ok() {
                let _ = std::fs::write(&marker, b"");
                let _ = app.emit("utalk-faces", library.status());
                return;
            }
        }
    });
}

#[tauri::command]
pub fn classic_faces(library: State<'_, Library>) -> Faces {
    library.status()
}

#[tauri::command]
pub async fn import_classic_faces(
    app: AppHandle,
    window: tauri::Window,
) -> CommandResult<Option<Faces>> {
    let Some(path) = dialogs::pick(&window, dialogs::Picker::Faces).await?.pop() else {
        return Ok(None);
    };
    let handle = app.clone();
    let faces = tokio::task::spawn_blocking(move || handle.state::<Library>().import(&path))
        .await
        .map_err(CommandError::from)?
        .map_err(CommandError::invalid)?;
    let _ = app.emit("utalk-faces", &faces);
    Ok(Some(faces))
}

#[tauri::command]
pub async fn remove_classic_faces(app: AppHandle) -> CommandResult<()> {
    let handle = app.clone();
    tokio::task::spawn_blocking(move || {
        handle.state::<Library>().remove()?;
        // Do not bring an automatically imported set back.
        if let Ok(data) = handle.path().app_local_data_dir() {
            let _ = std::fs::write(data.join(AUTO_MARKER), b"");
        }
        Ok::<_, String>(())
    })
    .await
    .map_err(CommandError::from)?
    .map_err(CommandError::io)?;
    let _ = app.emit("utalk-faces", Faces::default());
    Ok(())
}

#[tauri::command]
pub async fn classic_face_image(app: AppHandle, digest: String) -> CommandResult<String> {
    tokio::task::spawn_blocking(move || app.state::<Library>().image(&digest))
        .await
        .map_err(CommandError::from)?
        .ok_or_else(|| CommandError::not_found("没有这个表情"))
}

#[cfg(test)]
mod tests {
    use super::*;

    const GIF: &[u8] = b"GIF89a\x01\x00\x01\x00\x00\x00\x00;";
    fn gif(n: u8) -> Vec<u8> {
        let mut data = GIF.to_vec();
        data.push(n);
        data
    }
    fn png(n: u8) -> Vec<u8> {
        let mut data = b"\x89PNG\r\n\x1a\n".to_vec();
        data.push(n);
        data
    }
    fn table(rows: &str) -> String {
        format!(
            "\u{feff}<EmotionTable>\r\n<EmotionGroup Name=\"原创\" Index=\"-3\" Sys=\"true\">{rows}</EmotionGroup></EmotionTable>"
        )
    }

    fn source() -> tempfile::TempDir {
        let src = tempfile::tempdir().unwrap();
        let emotion = src.path().join("Emotion");
        std::fs::create_dir(&emotion).unwrap();
        std::fs::write(
            emotion.join(TABLE),
            table(concat!(
                r#"<Emotion Tips="微笑" Id="1251" Image="101.gif" Thumb="101.png" Index="1"/>"#,
                r#"<Emotion Tips=" 偷[笑] " Id="1252" Image="102.gif" Index="2"/>"#,
                r#"<Emotion Tips="缺图" Id="1253" Image="103.gif" Thumb="103.png" Index="3"/>"#,
                r#"<Emotion Tips="越界" Id="1254" Image="..\evil.gif" Index="4"/>"#,
                r#"<Emotion Tips="假图" Id="1255" Image="105.gif" Index="5"/>"#,
                r#"<Emotion Tips="重复" Id="1256" Image="106.gif" Index="6"/>"#,
            )),
        )
        .unwrap();
        std::fs::write(emotion.join("101.gif"), gif(1)).unwrap();
        std::fs::write(emotion.join("101.png"), png(1)).unwrap();
        std::fs::write(emotion.join("102.gif"), gif(2)).unwrap();
        std::fs::write(emotion.join("105.gif"), b"not an image").unwrap();
        std::fs::write(emotion.join("106.gif"), gif(1)).unwrap();
        std::fs::write(src.path().join("evil.gif"), gif(9)).unwrap();
        src
    }

    #[test]
    fn imports_valid_faces_by_digest() {
        let src = source();
        let data = tempfile::tempdir().unwrap();
        let dir = data.path().join("classic-faces");
        let library = Library::open(dir.clone());
        assert!(library.status().faces.is_empty());
        // The install folder and the Emotion folder both work.
        let faces = library.import(src.path()).unwrap().faces;
        let md5 = |d: &[u8]| hex(&Md5::digest(d));
        assert_eq!(
            faces,
            [
                Face {
                    name: "微笑".into(),
                    id: 1251,
                    index: 1,
                    image: md5(&gif(1)),
                    thumb: md5(&png(1)),
                    file: "101.gif".into(),
                },
                Face {
                    name: "偷笑".into(),
                    id: 1252,
                    index: 2,
                    image: md5(&gif(2)),
                    thumb: md5(&gif(2)),
                    file: "102.gif".into(),
                },
            ]
        );
        assert!(dir.join(format!("{}.gif", md5(&gif(1)))).is_file());
        assert!(dir.join(format!("{}.png", md5(&png(1)))).is_file());
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 4);
        assert_eq!(
            utalk_domain::faces::name(&md5(&png(1))).as_deref(),
            Some("微笑")
        );
        let url = library.image(&md5(&gif(1))).unwrap();
        assert_eq!(
            url,
            format!("data:image/gif;base64,{}", STANDARD.encode(gif(1)))
        );
        assert!(library.image(&md5(&gif(9))).is_none());
        assert!(library.image("../index.json").is_none());
        assert_eq!(utalk_domain::faces::by_file("101.gif"), Some(md5(&gif(1))));
        assert_eq!(utalk_domain::faces::by_id(1251), Some(md5(&gif(1))));

        // The index survives a restart.
        let reopened = Library::open(dir.clone());
        assert_eq!(reopened.status().faces, faces);
        reopened
            .import(&src.path().join("Emotion"))
            .map(|f| assert_eq!(f.faces, faces))
            .unwrap();

        // An index without file names (an older build) is imported again.
        let old: Vec<serde_json::Value> = faces
            .iter()
            .map(|f| {
                let mut v = serde_json::to_value(f).unwrap();
                v.as_object_mut().unwrap().remove("file");
                v
            })
            .collect();
        std::fs::write(dir.join(INDEX), serde_json::to_vec(&old).unwrap()).unwrap();
        let old = Library::open(dir.clone());
        assert!(old.stale && old.status().faces.is_empty());
        assert!(!reopened.stale);

        reopened.remove().unwrap();
        assert!(!dir.exists());
        assert!(reopened.status().faces.is_empty());
        assert!(reopened.image(&md5(&gif(1))).is_none());
    }

    #[test]
    fn refuses_folders_without_faces_and_keeps_the_old_set() {
        let src = source();
        let data = tempfile::tempdir().unwrap();
        let library = Library::open(data.path().join("classic-faces"));
        library.import(src.path()).unwrap();
        let empty = tempfile::tempdir().unwrap();
        assert!(library.import(empty.path()).is_err());
        std::fs::write(empty.path().join(TABLE), table("")).unwrap();
        assert!(library.import(empty.path()).is_err());
        std::fs::write(empty.path().join(TABLE), "<Emotion").unwrap();
        assert!(library.import(empty.path()).is_err());
        assert_eq!(library.status().faces.len(), 2);
        assert!(!data.path().join("classic-faces.new").exists());
    }
}
