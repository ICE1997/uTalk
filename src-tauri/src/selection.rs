//! Send only files chosen through a native dialog or a real OS drop.
//! The WebView confirms opaque tokens, never supplies local paths.
use super::{
    Connection,
    dialogs::{Picker, pick},
    node,
};
use serde::Serialize;
use std::{path::PathBuf, time::SystemTime};
use tauri::{DragDropEvent, Emitter, Manager, State, Window, WindowEvent};
use uuid::Uuid;

const LIMIT: usize = 32;
#[derive(Clone, Serialize)]
pub struct Picked {
    token: String,
    name: String,
    size: u64,
    items: Option<usize>,
    #[serde(skip)]
    folder: Option<utalk_core::Folder>,
    #[serde(skip)]
    path: PathBuf,
    #[serde(skip)]
    modified: SystemTime,
}

#[derive(Default)]
pub struct DropSlot(std::sync::Mutex<Option<(String, Vec<PathBuf>)>>);

pub fn drag(window: &Window, event: &WindowEvent) {
    let WindowEvent::DragDrop(event) = event else {
        return;
    };
    let (position, token) = match event {
        DragDropEvent::Enter { position, .. } | DragDropEvent::Over { position } => {
            (Some(position), None)
        }
        DragDropEvent::Drop { paths, position } => {
            let token = Uuid::new_v4().to_string();
            *window.state::<DropSlot>().0.lock().unwrap() = Some((token.clone(), paths.clone()));
            (Some(position), Some(token))
        }
        _ => (None, None),
    };
    let _ = window.emit("utalk-drag", (position.map(|p| [p.x, p.y]), token));
}

pub(super) async fn inspect(paths: Vec<PathBuf>) -> Result<Vec<Picked>, String> {
    if paths.len() > LIMIT {
        return Err(format!("每批最多选择 {LIMIT} 个文件"));
    }
    let mut files = vec![];
    let mut total_items = 0;
    for path in paths {
        let name = path
            .file_name()
            .and_then(|s| s.to_str())
            .ok_or("无法读取文件名")?
            .to_owned();
        let meta = tokio::fs::symlink_metadata(&path)
            .await
            .map_err(|e| format!("{name} · {e}"))?;
        let folder = if meta.is_dir() {
            let tree = utalk_core::Folder::inspect(path.clone())
                .await
                .map_err(|e| format!("{name} · {e}"))?;
            total_items += tree.items();
            if total_items > 10000 {
                return Err("每批文件夹合计最多 10000 项".into());
            }
            Some(tree)
        } else {
            None
        };
        if folder.is_none() && (!meta.is_file() || meta.len() == 0) {
            return Err(format!("「{name}」无法发送，请只选择非空普通文件"));
        }
        files.push(Picked {
            token: Uuid::new_v4().to_string(),
            name,
            size: folder.as_ref().map_or(meta.len(), utalk_core::Folder::size),
            items: folder.as_ref().map(utalk_core::Folder::items),
            folder,
            modified: meta.modified().map_err(|e| e.to_string())?,
            path,
        });
    }
    Ok(files)
}

#[tauri::command]
pub async fn choose_files(
    window: Window,
    state: State<'_, Connection>,
    drop_token: Option<String>,
    folder: Option<bool>,
) -> Result<Vec<Picked>, String> {
    let handle = node(&state).await?;
    let paths = if let Some(id) = drop_token {
        window
            .state::<DropSlot>()
            .0
            .lock()
            .unwrap()
            .take_if(|(token, _)| *token == id)
            .ok_or("请重新拖入文件")?
            .1
    } else {
        pick(
            &window,
            if folder == Some(true) {
                Picker::Folder
            } else {
                Picker::Files
            },
        )
        .await?
    };
    let files = inspect(paths).await?;
    let mut slot = state.lock().await;
    let session = slot
        .session
        .as_mut()
        .filter(|s| s.node.same_session(&handle))
        .ok_or("已断开连接")?;
    remember(&mut session.picked, &files);
    Ok(files)
}

// Bound pending, opaque choices across conversations. A cancelled picker
// must never invalidate the draft in another thread.
pub(crate) fn remember(pool: &mut Vec<Picked>, files: &[Picked]) {
    pool.extend_from_slice(files);
    let mut entries = pool.iter().filter_map(|f| f.items).sum::<usize>();
    while pool.len() > 256 || entries > 40000 {
        entries -= pool.remove(0).items.unwrap_or(0);
    }
}

#[tauri::command]
pub async fn preview_selection(
    state: State<'_, Connection>,
    token: String,
) -> Result<String, String> {
    let file = state
        .lock()
        .await
        .session
        .as_ref()
        .and_then(|s| {
            s.picked
                .iter()
                .find(|f| f.token == token && f.folder.is_none() && f.size <= 16 * 1024 * 1024)
        })
        .cloned()
        .ok_or("请重新选择图片")?;
    file.check().await?;
    crate::files::preview_path(file.path).await
}
pub(crate) fn take_selected(
    picked: &mut Vec<Picked>,
    tokens: &[String],
) -> Result<Vec<Picked>, String> {
    if tokens.is_empty()
        || tokens.len() > LIMIT
        || tokens
            .iter()
            .enumerate()
            .any(|(i, id)| tokens[..i].contains(id) || !picked.iter().any(|p| &p.token == id))
    {
        return Err("请重新选择要发送的文件".into());
    }
    let chosen: Vec<_> = tokens
        .iter()
        .map(|id| picked.iter().find(|f| f.token == *id).unwrap())
        .collect();
    if chosen.iter().filter_map(|f| f.items).sum::<usize>() > 10000 {
        return Err("每批文件夹合计最多 10000 项".into());
    }
    Ok(tokens
        .iter()
        .map(|id| picked.remove(picked.iter().position(|f| &f.token == id).unwrap()))
        .collect())
}

impl Picked {
    pub(crate) async fn picture_path(&self) -> Result<PathBuf, String> {
        self.check().await?;
        crate::files::preview_path(self.path.clone()).await?;
        Ok(self.path.clone())
    }
    pub(crate) async fn check(&self) -> Result<(), String> {
        let meta = tokio::fs::symlink_metadata(&self.path)
            .await
            .map_err(|e| e.to_string())?;
        if self.folder.is_some() {
            if !meta.is_dir() {
                return Err("文件夹已移动或变化，请重新选择".into());
            }
        } else if !meta.is_file()
            || meta.len() != self.size
            || meta.modified().ok() != Some(self.modified)
        {
            return Err("文件已移动或变化，请重新选择".into());
        }
        Ok(())
    }
    pub(super) async fn send_group(
        &self,
        handle: &utalk_core::Handle,
        room: &crate::rooms::Target,
        individual: bool,
        automatic: bool,
    ) -> Result<(), String> {
        self.check().await?;
        let checked = utalk_core::CheckedOffer::inspect(&self.path)
            .await
            .map_err(|e| e.to_string())?;
        if checked.folder() != self.folder.as_ref() {
            return Err("所选附件已变化，请重新选择".into());
        }
        self.check().await?;
        checked
            .plan_group(handle, room.clone().post(), individual, automatic)
            .await
            .map_err(|e| e.to_string())
    }
    pub(super) async fn send(
        &self,
        handle: &utalk_core::Handle,
        peer: &utalk_core::Peer,
        room: Option<&crate::rooms::Target>,
        picture: bool,
    ) -> Result<(), String> {
        if let Some(tree) = &self.folder {
            if picture {
                return Err("文件夹不能作为图片发送".into());
            }
            if let Some(room) = room {
                return handle
                    .post_folder(room.clone().post(), tree.clone())
                    .await
                    .map_err(|e| e.to_string());
            }
            return handle
                .offer_folder_for(peer, tree.clone())
                .await
                .map_err(|e| e.to_string());
        }
        self.check().await?;
        if picture {
            crate::files::preview_path(self.path.clone()).await?;
        }
        if let Some(room) = room {
            handle
                .post(room.clone().post(), Some((self.path.clone(), picture)))
                .await
        } else {
            handle.offer_for(peer, self.path.clone(), picture).await
        }
        .map_err(|e| e.to_string())
    }
}

#[cfg(all(windows, test))]
pub(crate) async fn verify_batch(
    app: &tauri::AppHandle,
    peer: utalk_core::Peer,
) -> Result<tempfile::TempDir, String> {
    use utalk_core::Stage;
    use utalk_storage::History;
    let win = app
        .get_webview_window("main")
        .ok_or("missing main")?
        .as_ref()
        .window();
    let db = app.state::<History>();
    let dir = tempfile::tempdir().map_err(|e| e.to_string())?;
    let target = dir.path().join("自定义目录");
    db.set_download_dir(target.to_str())
        .await
        .map_err(|e| e.to_string())?;
    let mut paths = vec![];
    for i in 0..7 {
        let path = dir.path().join(format!("第 {i} 份测试.bin"));
        std::fs::write(&path, vec![i; 262144]).map_err(|e| e.to_string())?;
        paths.push(path);
    }
    drag(
        &win,
        &WindowEvent::DragDrop(DragDropEvent::Drop {
            paths,
            position: tauri::PhysicalPosition::new(120., 120.),
        }),
    );
    let id = app
        .state::<DropSlot>()
        .0
        .lock()
        .unwrap()
        .as_ref()
        .unwrap()
        .0
        .clone();
    let selected = choose_files(win.clone(), app.state(), Some(id.clone()), None).await?;
    if choose_files(win.clone(), app.state(), Some(id), None)
        .await
        .is_ok()
    {
        return Err("drop token replay".into());
    }
    use crate::composition::{Composition, Part};
    let parts = selected
        .into_iter()
        .skip(1)
        .map(|p| Part::File {
            token: p.token,
            picture: false,
        })
        .collect();
    let draft = Composition {
        parts,
        reply: None,
        room: None,
        key: utalk_storage::journal::ECHO_KEY.into(),
        peer: peer.clone(),
    };
    let report =
        crate::composition::send_composition(app.clone(), app.state(), db.clone(), draft).await?;
    if report.submitted != 6 || report.error.is_some() {
        return Err(format!("batch failed {:?}", report.error));
    }
    let mut accepted = std::collections::HashSet::new();
    loop {
        let items = db.recent_transfers().await.map_err(|e| e.to_string())?;
        for row in &items {
            let t = &row.item;
            if !t.outgoing && t.stage == Stage::Waiting && accepted.insert(t.uid.clone()) {
                crate::files::accept_file(
                    win.clone(),
                    db.clone(),
                    app.state(),
                    t.uid.clone(),
                    None,
                    None,
                )
                .await?;
            }
        }
        if items.len() == 12 && items.iter().all(|r| r.item.stage == Stage::Completed) {
            if accepted.len() != 6 || target.join("第 0 份测试.bin").exists() {
                return Err("unexpected batch content".into());
            }
            for i in 1..=6 {
                let path = target.join(format!("第 {i} 份测试.bin"));
                if std::fs::read(path).map_err(|e| e.to_string())? != vec![i; 262144] {
                    return Err("wrong file bytes".into());
                }
            }
            // Simulate an earlier failed transfer of a real file. A retry
            // must create a new invitation for the same peer only.
            let original = items.iter().find(|r| r.item.outgoing).unwrap();
            let mut failed = original.item.clone();
            let mut journal =
                utalk_storage::journal::Journal::new(db.inner().clone(), Some(peer.addr));
            journal
                .push(utalk_core::Event::Online { peer: peer.clone() })
                .await
                .map_err(|e| e.to_string())?;
            failed.uid = Uuid::new_v4().to_string();
            for stage in [Stage::Waiting, Stage::Failed] {
                failed.stage = stage;
                journal
                    .push(utalk_core::Event::Transfer {
                        item: failed.clone(),
                    })
                    .await
                    .map_err(|e| e.to_string())?;
            }
            if crate::files::retry_file(app.state(), db.clone(), "other".into(), failed.uid.clone())
                .await
                .is_ok()
            {
                return Err("wrong recipient accepted".into());
            }
            crate::files::retry_file(
                app.state(),
                db.clone(),
                original.key.clone(),
                failed.uid.clone(),
            )
            .await?;
            loop {
                let rows = db.recent_transfers().await.map_err(|e| e.to_string())?;
                if rows.len() == 15
                    && rows[0].item.stage == Stage::Waiting
                    && !rows[0].item.outgoing
                    && rows[1].item.stage == Stage::Completed
                {
                    if rows[1].item.packet == failed.packet || rows[2].item.stage != Stage::Failed {
                        return Err("retry did not preserve original record".into());
                    }
                    crate::files::cancel_file(app.state(), rows[0].item.uid.clone()).await?;
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(30)).await;
            }
            std::fs::write(failed.path.unwrap(), b"changed").map_err(|e| e.to_string())?;
            if crate::files::retry_file(app.state(), db.clone(), original.key.clone(), failed.uid)
                .await
                .is_ok()
            {
                return Err("modified file was retried".into());
            }
            // Exercise the desktop command with a real received file. A changed
            // outgoing file or a row from another thread must never be sent.
            let received = items.iter().find(|r| !r.item.outgoing).unwrap();
            for (key, id) in [("other", received.id), (original.key.as_str(), original.id)] {
                if crate::chat::forward_file(
                    app.state(),
                    db.clone(),
                    key.into(),
                    id,
                    peer.clone(),
                    None,
                )
                .await
                .is_ok()
                {
                    return Err("invalid forward source accepted".into());
                }
            }
            crate::chat::forward_file(
                app.state(),
                db.clone(),
                received.key.clone(),
                received.id,
                peer,
                None,
            )
            .await?;
            loop {
                let rows = db.recent_transfers().await.map_err(|e| e.to_string())?;
                if rows.len() == 17
                    && rows[0].item.stage == Stage::Waiting
                    && !rows[0].item.outgoing
                    && rows[1].item.stage == Stage::Completed
                {
                    if rows[0].item.file.name != received.item.file.name
                        || rows[1].item.path != received.item.path
                    {
                        return Err("forwarded the wrong file".into());
                    }
                    crate::files::cancel_file(app.state(), rows[0].item.uid.clone()).await?;
                    return Ok(dir);
                }
                tokio::time::sleep(std::time::Duration::from_millis(30)).await;
            }
        }
        tokio::time::sleep(std::time::Duration::from_millis(30)).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn only_confirmed_files_are_consumed_once() {
        let d = tempfile::tempdir().unwrap();
        let paths: Vec<_> = ["甲.txt", "乙.txt", "丙.txt"]
            .map(|s| d.path().join(s))
            .to_vec();
        for p in &paths {
            std::fs::write(p, b"test").unwrap();
        }
        let mut folders = inspect(vec![d.path().into()]).await.unwrap();
        assert_eq!(folders[0].items, Some(3));
        assert_eq!(folders[0].size, 12);
        let json = serde_json::to_value(&folders[0]).unwrap();
        assert!(json.get("folder").is_none() && json.get("path").is_none());
        let id = folders[0].token.clone();
        assert_eq!(
            take_selected(&mut folders, std::slice::from_ref(&id))
                .unwrap()
                .len(),
            1
        );
        assert!(take_selected(&mut folders, &[id]).is_err());
        assert!(inspect(vec![paths[0].clone(); LIMIT + 1]).await.is_err());
        let mut files = inspect(paths).await.unwrap();
        let a = files[0].token.clone();
        let c = files[2].token.clone();
        assert!(take_selected(&mut files, &[a.clone(), a.clone()]).is_err());
        assert!(take_selected(&mut files, &["bogus".to_owned()]).is_err());
        let b = files[1].token.clone();
        remember(&mut files, &[]);
        let chosen = take_selected(&mut files, &[c, a.clone()]).unwrap();
        assert_eq!(chosen.len(), 2);
        assert_eq!(chosen[0].name, "丙.txt");
        assert_eq!(take_selected(&mut files, &[b]).unwrap()[0].name, "乙.txt");
        assert!(take_selected(&mut files, &[a]).is_err());
    }
}
