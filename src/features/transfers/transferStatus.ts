import type { Filter } from "@/types/transfers";
import type { Item } from "@/types/outbox";
import type { Transfer, TransferRecord } from "@/types/session";
import { groupRecipients } from "@/stores/session";

export type Status = Filter["status"];
export const statuses: Record<Status, string> = {
  all: "全部",
  active: "进行中",
  attention: "待处理",
  completed: "已完成",
};

type Recipient = ReturnType<typeof groupRecipients>[number];

function automatic(
  record: TransferRecord,
  member: Recipient,
  now = Date.now(),
) {
  const share = record.item.group_share;
  return !!(
    (member.status === "offline" || member.status === "interrupted") &&
    share?.durable &&
    member.individual &&
    (share.auto_until ?? 0) * 1000 > now
  );
}

export function memberStatus(
  record: TransferRecord,
  member: Recipient,
  now: number,
): Status {
  switch (member.status) {
    case "pending":
    case "queued":
      return "active";
    case "offline":
    case "interrupted":
      return automatic(record, member, now) ? "active" : "attention";
    case "failed":
    case "changed":
      return "attention";
    case "sent":
    case "delivered":
      return "completed";
    default:
      return "all";
  }
}

export function deliveredImage(t: Transfer) {
  return !!(
    t.outgoing &&
    t.file.image &&
    t.image_acknowledged &&
    !t.done &&
    (t.stage === "waiting" ||
      t.stage === "expired" ||
      (t.stage === "cancelled" && t.interrupted))
  );
}

// 和存储层的 file_page 保持一致。群文件只出现一次，有人需要手动处理时优先提示。
export function transferStatus(record: TransferRecord, now: number): Status {
  const members = groupRecipients(record);
  if (members.length) {
    let status: Status = "completed";
    for (const member of members) {
      const part = memberStatus(record, member, now);
      if (part === "attention") return part;
      if (part === "active" || (status === "completed" && part === "all"))
        status = part;
    }
    return status;
  }
  const t = record.item;
  if (t.stage === "completed") return "completed";
  if (t.stage === "transferring" || t.stage === "queued") return "active";
  if (t.stage === "waiting" && !t.outgoing) return "attention";
  if (t.outbox_managed) return "all";
  if (deliveredImage(t)) return "completed";
  if (
    t.outgoing &&
    t.file.image &&
    !t.done &&
    t.classic_document &&
    t.stage === "cancelled"
  )
    return "all";
  if (t.stage === "waiting") return "active";
  if (t.stage === "failed" || (t.stage === "cancelled" && t.interrupted))
    return "attention";
  return "all";
}

export function pendingStatus(item: Item): Status {
  switch (item.state) {
    case "waiting":
    case "sending":
      return "active";
    case "expired":
      return "all";
    default:
      return "attention";
  }
}
