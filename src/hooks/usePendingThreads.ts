import { outboxApi } from "@/api/outbox";
import { desktopEvents } from "@/api/events";
import { useEffect, useMemo, useState } from "react";
import { isTauri } from "@tauri-apps/api/core";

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

/** Conversations with messages queued for sending, marked "待发送". */
export function usePendingThreads(enabled: boolean) {
  const { queued, warning } = useQueuedThreads(enabled);
  const reasons = useMemo(() => {
    const result = new Map<string, string>();
    if (enabled) for (const key of queued) result.set(key, "待发送");
    return result;
  }, [enabled, queued]);
  return { reasons, warning };
}
