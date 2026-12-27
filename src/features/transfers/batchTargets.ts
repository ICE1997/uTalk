import { classicMemberId } from "@/features/groups/rooms";
import { wasInterrupted } from "@/lib/recovery";
import type { Contact, TransferRecord, Transfer } from "@/types/session";
import type { Filter } from "@/types/transfers";
import { inProgress, canFiles, groupRecipients } from "@/stores/session";
import { memberStatus, transferStatus } from "./transferStatus";

export const BATCH_LIMIT = 128;
export type Operation =
  | "accept"
  | "reject"
  | "pause"
  | "continue"
  | "cancel"
  | "cancelWaiting"
  | "retry"
  | "recover";

export function eligible(
  record: TransferRecord,
  op: Operation,
  peers: Record<string, Contact>,
) {
  const { key, item } = record;
  if (item.outgoing && key.startsWith("room:")) return false;
  if (item.outbox_managed || transferStatus(record, Date.now()) === "completed")
    return false;
  const invitation = !item.outgoing && item.stage === "waiting";
  if (op === "reject") return invitation;
  if (op === "cancel") return !invitation && inProgress(item);
  if (op === "cancelWaiting") return false;
  if (op === "accept") {
    const peer = peers[key];
    if (!invitation || !peer || peer.changed) return false;
    if (!peer.seat)
      return (
        peer.online &&
        (!key.startsWith("nwt:") || !item.addr || item.addr === peer.addr)
      );
    const link = item.group_share;
    return !!(
      link &&
      peer.seat.native?.synced &&
      peer.seat.state === "active" &&
      peer.seat.room.members.some((m) => m.joined && m.id === link.member) &&
      Object.values(peers).some(
        (c) =>
          c.online &&
          !c.changed &&
          classicMemberId(c) === link.member &&
          (!item.addr || item.addr === c.addr),
      )
    );
  }
  if (op === "pause" || op === "continue")
    return (
      item.stage === "transferring" && !!item.paused === (op === "continue")
    );
  if (inProgress(item) || item.stage === "rejected") return false;
  if (wasInterrupted(item) !== (op === "recover")) return false;
  const contact = peers[key];
  if (!contact || contact.changed) return false;
  if (item.outgoing)
    return (
      !item.folder &&
      !!contact.online &&
      canFiles(contact) &&
      (!key.startsWith("nwt:") || !item.addr || item.addr === contact.addr)
    );
  if (
    !item.group_share ||
    !contact.seat?.native?.synced ||
    contact.seat.state !== "active"
  )
    return false;
  const sender = item.group_share.member;
  return (
    contact.seat.room.members.some((m) => m.id === sender && m.joined) &&
    Object.values(peers).some((c) => classicMemberId(c) === sender)
  );
}

export type Members = ReturnType<typeof groupRecipients>;
export type Target = TransferRecord & { recipients?: Members };
export function memberTargets(
  record: TransferRecord,
  op: Operation,
  scope: Filter["status"],
  progress: Record<string, Transfer> = {},
) {
  // 一张群卡片可能包含多种进度。批量操作只影响当前筛选对应的成员。
  const now = Date.now();
  return groupRecipients(record).filter((recipient) => {
    const status = memberStatus(record, recipient, now);
    if (scope !== "all" && scope !== status) return false;
    if (recipient.status === "pending") {
      const transfer = progress[recipient.uid];
      return (
        op === "cancel" ||
        ((op === "pause" || op === "continue") &&
          transfer?.stage === "transferring" &&
          !!transfer.paused === (op === "continue"))
      );
    }
    if (!record.item.group_share?.durable) return false;
    if (
      recipient.status === "offline" ||
      (recipient.status === "interrupted" && status === "active")
    )
      return op === "cancelWaiting";
    if (op === "recover") return recipient.status === "interrupted";
    if (op === "retry") return recipient.status === "failed";
    if (op === "cancel")
      return ["failed", "interrupted"].includes(recipient.status);
    return false;
  });
}
export function selectable(
  record: TransferRecord,
  peers: Record<string, Contact>,
  scope: Filter["status"],
) {
  // Cancel eligibility depends on the member state, never on byte progress.
  if (record.item.outgoing && record.key.startsWith("room:"))
    return (
      memberTargets(record, "cancel", scope).length > 0 ||
      memberTargets(record, "cancelWaiting", scope).length > 0
    );
  const { item } = record;
  if (inProgress(item))
    return eligible(
      record,
      !item.outgoing && item.stage === "waiting" ? "reject" : "cancel",
      peers,
    );
  return eligible(record, wasInterrupted(item) ? "recover" : "retry", peers);
}

export function batchTargets(
  list: TransferRecord[],
  op: Operation,
  scope: Filter["status"],
  peers: Record<string, Contact>,
  progress: Record<string, Transfer>,
): Target[] {
  const targets: Target[] = [];
  for (const record of list) {
    if (eligible(record, op, peers)) targets.push(record);
    else {
      const recipients = memberTargets(record, op, scope, progress);
      if (recipients.length) targets.push({ ...record, recipients });
    }
    if (targets.length === BATCH_LIMIT) break;
  }
  return targets;
}
