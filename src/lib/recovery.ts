import type { TransferRecord, Contact, Transfer } from "@/types/session";
import { inProgress } from "@/stores/session";
function sameFile(a: Transfer, b: Transfer) {
  return (
    a.outgoing === b.outgoing &&
    !!a.folder === !!b.folder &&
    a.file.name === b.file.name &&
    (!a.file.size || !b.file.size || a.file.size === b.file.size) &&
    (!a.file.modified ||
      !b.file.modified ||
      a.file.modified === b.file.modified) &&
    a.group_share?.member === b.group_share?.member &&
    (!a.addr || !b.addr || a.addr === b.addr)
  );
}

// A historical partial is a hint. The transfer layer checks the actual
// directory, metadata, digest and overlap after the peer opens the stream.
export function retainedHint(
  rows: TransferRecord[],
  key: string,
  item: Transfer,
) {
  if (item.outgoing || item.file.image || item.stage !== "waiting") return 0;
  const id = rows.find((r) => r.item.uid === item.uid)?.id;
  if (!id) return 0;
  for (const r of rows) {
    if (r.id >= id || r.key !== key || !sameFile(r.item, item)) continue;
    if (r.item.stage === "completed") return 0;
    if (r.item.retained) return r.item.retained;
  }
  return 0;
}

export function wasInterrupted(t: Transfer) {
  return !!t.interrupted || (t.stage === "failed" && (t.retained ?? 0) > 0);
}

export function latestIssue(rows: TransferRecord[], p: Contact) {
  if (!p.online || p.changed || p.seat) return;
  return rows.find(
    (r) =>
      r.key === p.key &&
      !r.item.file.image &&
      !r.item.outbox_managed &&
      wasInterrupted(r.item) &&
      (!p.nwt_uid || !r.item.addr || r.item.addr === p.addr) &&
      !rows.some(
        (other) =>
          other.key === p.key &&
          other.id > r.id &&
          sameFile(r.item, other.item) &&
          (inProgress(other.item) || other.item.stage === "completed"),
      ),
  );
}
