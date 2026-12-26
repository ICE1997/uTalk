//! Send only files chosen through a native dialog or a real OS drop.
//! The WebView confirms opaque tokens, never supplies local paths.
use super::{
    Connection,
    dialogs::{Picker, pick},
    node,
};
use serde::Serialize;
use std::{net::SocketAddrV4, path::PathBuf, time::SystemTime};
use tauri::{DragDropEvent, Emitter, Manager, State, Window, WindowEvent};
use uuid::Uuid;

const LIMIT: usize = 32;
#[derive(Clone, Serialize)]
pub struct Picked {
    token: String,
    name: String,
    size: u64,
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

async fn inspect(paths: Vec<PathBuf>) -> Result<Vec<Picked>, String> {
    if paths.len() > LIMIT {
        return Err(format!("每批最多选择 {LIMIT} 个文件"));
    }
    let mut files = vec![];
    for path in paths {
        let name = path
            .file_name()
            .and_then(|s| s.to_str())
            .ok_or("无法读取文件名")?
            .to_owned();
        let meta = tokio::fs::symlink_metadata(&path)
            .await
            .map_err(|e| format!("{name} · {e}"))?;
        if !meta.is_file() || meta.len() == 0 {
            return Err(format!("「{name}」无法发送，请只选择非空普通文件"));
        }
        files.push(Picked {
            token: Uuid::new_v4().to_string(),
            name,
            size: meta.len(),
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
) -> Result<Vec<Picked>, String> {
    let addr = node(&state).await?.addr();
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
        pick(&window, Picker::Files).await?
    };
    let files = inspect(paths).await?;
    let mut slot = state.lock().await;
    let session = slot
        .session
        .as_mut()
        .filter(|s| s.node.addr() == addr)
        .ok_or("已断开连接")?;
    session.picked = files.clone();
    Ok(files)
}

#[derive(Serialize)]
pub struct Problem {
    token: String,
    reason: String,
}
fn take_selected(picked: &mut Vec<Picked>, tokens: &[String]) -> Result<Vec<Picked>, String> {
    if tokens.is_empty()
        || tokens.len() > LIMIT
        || tokens
            .iter()
            .enumerate()
            .any(|(i, id)| tokens[..i].contains(id) || !picked.iter().any(|p| &p.token == id))
    {
        return Err("请重新选择要发送的文件".into());
    }
    Ok(std::mem::take(picked)
        .into_iter()
        .filter(|f| tokens.contains(&f.token))
        .collect())
}

#[tauri::command]
pub async fn send_files(
    state: State<'_, Connection>,
    addr: SocketAddrV4,
    user: String,
    host: String,
    tokens: Vec<String>,
) -> Result<Vec<Problem>, String> {
    let (handle, selected) = {
        let mut slot = state.lock().await;
        let session = slot.session.as_mut().ok_or("已断开连接")?;
        (
            session.node.clone(),
            take_selected(&mut session.picked, &tokens)?,
        )
    };
    let mut failures = vec![];
    for p in selected {
        let result = match tokio::fs::symlink_metadata(&p.path).await {
            Ok(meta)
                if meta.is_file()
                    && meta.len() == p.size
                    && meta.modified().ok() == Some(p.modified) =>
            {
                handle
                    .offer(addr, user.clone(), host.clone(), p.path, false)
                    .await
                    .map_err(|e| e.to_string())
            }
            _ => Err("文件已移动或变化，请重新选择".into()),
        };
        if let Err(reason) = result {
            failures.push(Problem {
                token: p.token,
                reason,
            })
        }
    }
    Ok(failures)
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
        assert!(inspect(vec![d.path().into()]).await.is_err());
        assert!(inspect(vec![paths[0].clone(); LIMIT + 1]).await.is_err());
        let mut files = inspect(paths).await.unwrap();
        let a = files[0].token.clone();
        let c = files[2].token.clone();
        assert!(take_selected(&mut files, &[a.clone(), a.clone()]).is_err());
        assert!(take_selected(&mut files, &["bogus".to_owned()]).is_err());
        let chosen = take_selected(&mut files, &[a.clone(), c]).unwrap();
        assert_eq!(chosen.len(), 2);
        assert_eq!(chosen[1].name, "丙.txt");
        assert!(take_selected(&mut files, &[a]).is_err());
    }
}
