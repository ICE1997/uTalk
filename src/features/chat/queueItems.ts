import { outboxApi } from "@/api/outbox";
import { canFolders, peerInfo, useSession } from "@/stores/session";
import type { Item } from "@/types/outbox";
import type { Contact } from "@/types/session";
import {
  acceptsQueue,
  sameRecipient,
  TEXT_LIMIT,
} from "./attachments/delivery";

function expired(item: Item) {
  return item.expires != null && item.expires * 1000 <= Date.now();
}

export function waiting(item: Item) {
  return (
    (item.state === "waiting" || item.state === "manual") && !expired(item)
  );
}

// 后端按 id 排队。编辑后的消息沿用原 id，不能按类型分组或挪到同批附件之后。
export function orderedItems(rows: Item[]): Item[] {
  return rows
    .map((item): Item =>
      (item.state === "waiting" ||
        item.state === "manual" ||
        item.state === "failed") &&
      expired(item)
        ? { ...item, state: "expired" }
        : item,
    )
    .sort((a, b) => a.id - b.id);
}

// 两处列表都先经过 orderedItems。过期记录可查看和移除，不再占用待发名额。
export function usedQueueSlots(items: Item[]) {
  return items.filter((item) => item.state !== "expired").length;
}

export function nextRefresh(items: Item[]) {
  let deadline = Infinity;
  for (const item of items) {
    if (item.expires && ["waiting", "manual", "failed"].includes(item.state))
      deadline = Math.min(deadline, item.expires);
  }
  if (Number.isFinite(deadline))
    return Math.min(
      2147483647,
      Math.max(100, deadline * 1000 - Date.now() + 100),
    );
}

function trusted(person: Contact, item: Item) {
  if (person.key === "local:echo" && (item.images || item.file)) return false;
  return person.key === item.key && !person.changed && acceptsQueue(person);
}

// 原生图文需要同时具备文字和文件通道，文件夹另有独立端口。
function missingChannel(person: Contact, item: Item) {
  if (item.file?.items) return canFolders(person) ? null : "等待文件夹通道";
  if (!item.file && !person.fingerprint && !person.native_chat)
    return "等待文字通道";
  if (
    (item.file || item.images) &&
    !person.fingerprint &&
    !person.native_file_port
  )
    return "等待文件通道";
  return null;
}

export function ready(person: Contact | undefined, item: Item) {
  return (
    !!person?.online && trusted(person, item) && !missingChannel(person, item)
  );
}

export function canEdit(person: Contact | undefined, item: Item) {
  return (
    !!person &&
    trusted(person, item) &&
    !item.mcp &&
    !item.file &&
    !item.images &&
    waiting(item)
  );
}

export function canSubmit(person: Contact | undefined, item: Item) {
  return (
    !item.mcp &&
    !expired(item) &&
    (waiting(item) || item.state === "failed") &&
    ready(person, item)
  );
}

export function describe(person: Contact | undefined, item: Item) {
  if (item.state === "sending") return "发送中";
  if (item.state === "unknown") return "结果未知，请核对记录";
  if (item.state === "changed") {
    if (item.forwarded) return "原消息或附件已失效，请重新转发";
    if (item.reply != null)
      return item.images
        ? "引用或图片已失效，请重新选择"
        : "引用已失效，请重新选择";
    return item.images ? "图片已失效，请重新选择" : "源文件已变更，请重新选择";
  }
  if (item.state === "expired" || expired(item)) return "已过期";
  if (!person) return "未找到原联系人";
  if (!trusted(person, item)) return "设备身份异常";
  if (item.state === "failed") return "发送失败";
  if (person.online) {
    const missing = missingChannel(person, item);
    if (missing) return missing;
  }
  if (item.state === "manual") return "待手动发送";
  if (item.file?.attempts) return "传输中断，等待重连";
  return person.online ? "等待发送" : "等待上线";
}

export function editError(item: Item, text: string) {
  if (!text.trim()) return "正文不能为空";
  const limit = item.body_limit ?? TEXT_LIMIT;
  return Array.from(text).length > limit ? "正文最多 " + limit + " 个字符" : "";
}

function currentRecipient(person: Contact) {
  const current = useSession.getState().peers[person.key];
  if (!current || !sameRecipient(person, current))
    throw Error("联系人状态已变化，请重新确认");
  return current;
}

export async function saveText(person: Contact, item: Item, text: string) {
  const current = currentRecipient(person);
  if (!canEdit(current, item)) throw Error("无法编辑这条消息");
  const error = editError(item, text);
  if (error) throw Error(error);
  // 更新原行，仅修改正文。原始引用和同批附件的有效期由存储层保留。
  await outboxApi.enqueueText({
    key: item.key,
    peer: peerInfo(current),
    text,
    schedule: { id: item.id, manual: item.state === "manual", ttl: null },
  });
}

export async function submitItem(person: Contact, item: Item) {
  const current = currentRecipient(person);
  if (!canSubmit(current, item))
    throw Error("当前无法发送，请检查连接和消息状态");
  await outboxApi.submit({
    key: item.key,
    peer: peerInfo(current),
    id: item.id,
  });
}
