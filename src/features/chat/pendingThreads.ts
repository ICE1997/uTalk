import { outboxApi } from "@/api/outbox";
import { desktopEvents } from "@/api/events";
import { useEffect, useMemo, useState } from "react";
import { isTauri } from "@tauri-apps/api/core";
import { usePersonal } from "@/stores/personal";
import { useShallow } from "zustand/react/shallow";
import type { Contact, TransferRecord } from "@/types/session";
import { groupRecipients, useSession } from "@/stores/session";

function useQueuedThreads(enabled: boolean) {
  const [queued, setQueued] = useState<string[]>([]);
  const [warning, warn] = useState(false);
  useEffect(() => {
    if (!enabled || !isTauri()) return;
    let live = true;
    let generation = 0;
    async function load() {
      if (!live) return;
      const token = ++generation;
      try {
        const keys = await outboxApi.keys();
        if (!live || token !== generation) return;
        // SQLite returns sorted, unique keys. Editing an item or retrying
        // one member usually leaves the list of affected threads unchanged.
        setQueued((old) =>
          old.length === keys.length && old.every((key, i) => key === keys[i])
            ? old
            : keys,
        );
        warn(false);
      } catch {
        // Keep the last successful snapshot until the next event or focus.
        if (live && token === generation) warn(true);
      }
    }
    let frame = 0;
    const listener = desktopEvents.outbox(() => {
      if (live && !frame)
        frame = requestAnimationFrame(() => {
          frame = 0;
          void load();
        });
    });
    void listener.then(load).catch(() => {
      if (live) warn(true);
    });
    window.addEventListener("focus", load);
    return () => {
      live = false;
      cancelAnimationFrame(frame);
      window.removeEventListener("focus", load);
      void listener.then((stop) => stop()).catch(() => {});
    };
  }, [enabled]);
  return { queued, warning: enabled && warning };
}

function needsAttention(row: TransferRecord) {
  const { item } = row;
  return (
    (!item.outgoing && item.stage === "waiting") ||
    item.interrupted ||
    item.stage === "failed" ||
    (item.group_share?.durable &&
      groupRecipients(row).some((d) =>
        ["failed", "interrupted", "changed"].includes(d.status),
      ))
  );
}

export function usePendingThreads(enabled: boolean, pending: boolean) {
  // Regular recents only need queued keys. Progress on unrelated files
  // should not invalidate the filtered list or its sort order either.
  const marks = usePersonal((s) => (pending ? s.marks : null));
  const transfers = useSession(
    useShallow((s) => (pending ? s.transfers.filter(needsAttention) : null)),
  );
  const { queued, warning } = useQueuedThreads(enabled);
  const reasons = useMemo(() => {
    const result = new Map<string, string>();
    if (!enabled) return result;
    for (const row of transfers ?? []) {
      const { key, item } = row;
      if (!item.outgoing && item.stage === "waiting") result.set(key, "待接收");
      else if (!result.has(key)) result.set(key, "传输异常");
    }
    for (const row of marks ?? []) {
      if (row.action) result.set(row.key, "待办");
      else if (row.due !== null && !result.has(row.key))
        result.set(row.key, "提醒");
    }
    for (const key of queued) result.set(key, "待发送");
    return result;
  }, [enabled, marks, transfers, queued]);
  return { reasons, warning };
}

export function pendingReason(p: Contact, reasons: Map<string, string>) {
  return (
    reasons.get(p.key) ??
    (p.seat?.state === "invited"
      ? "群邀请"
      : !p.last?.recalled && p.last?.status === "timeout"
        ? "未确认"
        : "")
  );
}
