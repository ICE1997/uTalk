import type { Contact } from "@/types/session";
import type { Block } from "@/stores/drafts";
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
