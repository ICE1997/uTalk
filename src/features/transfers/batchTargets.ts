import { classicMemberId } from "@/features/groups/rooms";
import { wasInterrupted } from "@/lib/recovery";
import type { Contact, TransferRecord, Transfer } from "@/types/session";
import { inProgress, canFiles, groupRecipients } from "@/stores/session";

export const BATCH_LIMIT = 128;
export type Operation =
  "accept" | "pause" | "continue" | "cancel" | "retry" | "recover";

export function eligible(
  record: TransferRecord,
  op: Operation,
  peers: Record<string, Contact>,
) {
  const { key, item } = record;
  if (item.outgoing && key.startsWith("room:")) return false;
  if (op === "accept") {
    const peer = peers[key];
    if (item.outgoing || item.stage !== "waiting" || !peer || peer.changed)
      return false;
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
  if (op === "cancel") return inProgress(item);
  if (
    inProgress(item) ||
    item.stage === "completed" ||
    item.stage === "rejected"
  )
    return false;
  if (op === "recover" && !wasInterrupted(item)) return false;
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
  scope: string,
  progress: Record<string, Transfer>,
) {
  return groupRecipients(record).filter((recipient) => {
    const transfer = progress[recipient.uid];
    const pending = recipient.status === "pending";
    if (
      scope === "waiting" &&
      (!pending || (transfer && transfer.stage !== "waiting"))
    )
      return false;
    if (scope === "active" && !pending) return false;
    if (
      !["all", "waiting", "active"].includes(scope) &&
      scope !== recipient.status
    )
      return false;
    if (op === "pause" || op === "continue")
      return (
        pending &&
        transfer?.stage === "transferring" &&
        !!transfer.paused === (op === "continue")
      );
    if (op === "cancel" && pending) return true;
    if (!record.item.group_share?.durable) return false;
    if (op === "recover") return recipient.status === "interrupted";
    if (op === "cancel" || op === "retry")
      return ["failed", "interrupted", "offline"].includes(recipient.status);
    return false;
  });
}
export function selectable(
  record: TransferRecord,
  peers: Record<string, Contact>,
  scope: string,
  progress: Record<string, Transfer>,
) {
  return (
    eligible(record, "cancel", peers) ||
    eligible(record, "retry", peers) ||
    memberTargets(record, "cancel", scope, progress).length > 0
  );
}

export function batchTargets(
  list: TransferRecord[],
  op: Operation,
  scope: string,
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
