import { useEffect, useMemo, useState } from "react";
import { invoke, isTauri } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { usePersonal } from "./personal";
import { groupRecipients, useSession, type Contact } from "./session";

type Queued = { key: string };

function useQueuedThreads(enabled: boolean) {
  const [queued, setQueued] = useState<Set<string>>(() => new Set());
  const [warning, warn] = useState(false);
  useEffect(() => {
    if (!enabled || !isTauri()) return;
    let live = true;
    let generation = 0;
    async function load() {
      if (!live) return;
      const token = ++generation;
      const results = await Promise.allSettled([
        invoke<Queued[]>("all_queued"),
        invoke<Queued[]>("room_text_tasks"),
      ]);
      if (live && token === generation) {
        // The outbox includes text and per-member rows. Store only thread IDs.
        const keys = new Set<string>();
        for (const result of results)
          if (result.status === "fulfilled")
            for (const row of result.value) keys.add(row.key);
        setQueued(keys);
        warn(results.some((result) => result.status === "rejected"));
      }
    }
    let frame = 0;
    const listener = listen("utalk-outbox", () => {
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

export function usePendingThreads(enabled: boolean) {
  const marks = usePersonal((s) => (enabled ? s.marks : null));
  const transfers = useSession((s) => (enabled ? s.transfers : null));
  const { queued, warning } = useQueuedThreads(enabled);
  const reasons = useMemo(() => {
    const result = new Map<string, string>();
    if (!enabled) return result;
    for (const row of transfers ?? []) {
      const { key, item } = row;
      if (!item.outgoing && item.stage === "waiting") result.set(key, "待接收");
      else if (
        !result.has(key) &&
        (item.interrupted ||
          item.stage === "failed" ||
          (item.group_share?.durable &&
            groupRecipients(row).some((d) =>
              ["failed", "interrupted", "changed"].includes(d.status),
            )))
      )
        result.set(key, "传输异常");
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
