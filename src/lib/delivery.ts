import type { Contact } from "@/types/session";
import type { Block, Draft } from "@/stores/drafts";
import { canFiles, canFolders, canText } from "@/stores/session";

export function acceptsQueue(contact: Contact) {
  if (contact.seat) return false;
  const signed = /^[a-f0-9]{64}$/i.test(contact.fingerprint ?? "");
  if (contact.key === "local:echo")
    return signed && !contact.native_chat && contact.addr.startsWith("127.");
  // 仅由地址发现的占位设备还没有名片，不能把草稿交给它。
  if (signed) return true;
  if (contact.discovery_only && !contact.native_profile && !contact.nwt_thread)
    return false;
  return (
    contact.client === "内网通" && /^[a-f0-9]{32}$/i.test(contact.nwt_uid ?? "")
  );
}

export function sameRecipient(before: Contact, current?: Contact) {
  return (
    !!current &&
    !current.changed &&
    before.key === current.key &&
    before.addr === current.addr &&
    before.nwt_uid === current.nwt_uid &&
    before.fingerprint === current.fingerprint &&
    before.node === current.node &&
    before.seat?.room.version === current.seat?.room.version
  );
}

// 任一附件仍在等通道时，整批交给待发队列，避免先发出其中的文字。
export function needsQueue(contact: Contact, parts: Block[]) {
  if (!contact.online || !canText(contact)) return true;
  return parts.some((item) => {
    if (item.kind === "text") return false;
    return item.kind === "file" && item.items
      ? !canFolders(contact)
      : !canFiles(contact);
  });
}

// 与 Rust rich_run 一致。无图片时文字逐段投递，普通文件或文件夹单独占一项。
function documentLength(parts: Block[], start: number) {
  let images = 0;
  let end = start;
  while (end < parts.length && end - start < 33) {
    const part = parts[end];
    if (part.kind === "file" && !part.picture) break;
    if (part.kind !== "text") {
      if (images === 16) break;
      images++;
    }
    end++;
  }
  return images ? end - start : 1;
}

export function queueEntries(contact: Contact, parts: Block[]) {
  if (contact.fingerprint) return parts.length;
  let count = 0;
  for (let i = 0; i < parts.length; i += documentLength(parts, i)) {
    count++;
  }
  return count;
}

export const TEXT_LIMIT = 4096;

// 离线时用队列记录的设备身份，在线时按实际的文字和图文通道判断。
// 预览中的换行及图片占位不占正文。只有第一条含文字的消息会附上引用。
export function lengthError(
  contact: Contact,
  parts: Block[],
  reply: Draft["reply"],
  queued: boolean,
) {
  const native = queued
    ? !contact.fingerprint
    : contact.seat
      ? !!contact.seat.native
      : !!contact.native_chat;
  const rich =
    native &&
    (queued ||
      contact.seat ||
      (contact.native_file_port && !contact.fingerprint));
  const submitted = parts.filter((p) => p.kind !== "text" || p.text.trim());
  let prefix = 0;
  if (native && reply) {
    // 单聊 “> 摘要\n”，原生群 “「作者：摘要」\n”。
    prefix =
      Array.from(reply.excerpt).length +
      (contact.seat ? 4 + Array.from(reply.name ?? "").length : 3);
  }
  for (let start = 0; start < submitted.length;) {
    const end = start + (rich ? documentLength(submitted, start) : 1);
    let count = 0;
    for (let i = start; i < end; i++) {
      const part = submitted[i];
      if (part.kind === "text") count += Array.from(part.text).length;
    }
    if (count + prefix > TEXT_LIMIT) {
      const kind = queued ? "离线文字" : native ? "内网通文字" : "每段文字";
      const note = prefix
        ? "（含引用，正文最多 " + (TEXT_LIMIT - prefix) + " 字）"
        : "";
      return kind + "最多 " + TEXT_LIMIT + " 个字符" + note + "，需分条发送";
    }
    if (count) prefix = 0;
    start = end;
  }
  return "";
}
