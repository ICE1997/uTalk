use super::*;
pub fn folder_offer(o: &FolderOffer) -> Vec<u8> {
    encode(
        1013,
        format!(
            "<TASK_ID>{}</TASK_ID><FOLDER_NAME>{}</FOLDER_NAME><FOLDER_SIZE>{}</FOLDER_SIZE><MAX_ITEM_PATH>{}</MAX_ITEM_PATH><MAX_ITEM_SIZE>{}</MAX_ITEM_SIZE><OFFLINE>0</OFFLINE>",
            escape(&o.task),
            // Classic shows the leaf after the last backslash. Never disclose the source path.
            escape(&format!("C:\\{}", o.name)),
            o.size,
            o.max_path,
            o.max_file
        ),
    )
}
pub fn folder_op(task: &str, receiver: bool, op: u8) -> Vec<u8> {
    encode(
        if receiver { 1015 } else { 1014 },
        format!("<TASK_ID>{}</TASK_ID><OP>{op}</OP>", escape(task)),
    )
}
/// Ask the folder receiver to dial our folder reverse port. `task` is the
/// folder's own TASK_ID from 1013. The receiver echoes it in the stream hello.
pub fn reverse_folder(task: &str) -> Vec<u8> {
    encode(1020, format!("<TASK_ID>{}</TASK_ID>", escape(task)))
}
/// A folder TASK_ID: Classic uses a braced GUID, uTalk 32 hex digits.
pub(super) fn folder_task<'a>(root: Node<'a, '_>) -> Option<&'a str> {
    let task = field(root, "TASK_ID")?.trim();
    (!task.is_empty()
        && task.len() <= 128
        && task
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_:.{}".contains(&b)))
    .then_some(task)
}
pub(super) fn parse_folder(code: u32, root: Node) -> Option<Payload> {
    let task = folder_task(root)?;
    if code != 1013 {
        let op = field(root, "OP")?.parse().ok()?;
        return (1..=3).contains(&op).then(|| Payload::FolderOp {
            task: task.into(),
            from_receiver: code == 1015,
            op,
        });
    }
    if field(root, "OFFLINE").unwrap_or("0") != "0" {
        return None;
    }
    let offer = FolderOffer {
        task: task.into(),
        name: field(root, "FOLDER_NAME")?
            .rsplit(['\\', '/'])
            .next()?
            .into(),
        size: number(field(root, "FOLDER_SIZE")?)?,
        max_path: number(field(root, "MAX_ITEM_PATH")?)?,
        max_file: number(field(root, "MAX_ITEM_SIZE")?)?,
    };
    (offer.max_path <= utalk_domain::MAX_RELATIVE_PATH as u64 && offer.max_file <= offer.size)
        .then_some(Payload::Folder(offer))
}
