import { outboxApi } from "@/api/outbox";
import { desktopEvents } from "@/api/events";
import { useEffect, useState } from "react";
import type { Item } from "@/types/outbox";
import { nextRefresh, orderedItems } from "@/lib/queueItems";

/** Queued texts and files for one conversation, kept fresh from outbox events. */
export function useQueuedItems(key?: string) {
  const [items, setItems] = useState<Item[]>([]);
  useEffect(() => {
    if (!key) {
      setItems([]);
      return;
    }
    let serial = 0;
    let active = true;
    let timer: number | undefined;
    const load = async () => {
      if (!active) return;
      const id = ++serial;
      const rows = await outboxApi.texts({ key }).catch(() => []);
      if (serial !== id) return;
      const items = orderedItems(rows.filter((row) => row.key === key));
      setItems(items);
      window.clearTimeout(timer);
      const delay = nextRefresh(items);
      if (delay != null) timer = window.setTimeout(load, delay);
    };
    const sub = desktopEvents.outbox((e) => {
      if (active && e.payload === key) void load();
    });
    void sub.then(load);
    return () => {
      active = false;
      serial++;
      window.clearTimeout(timer);
      void sub.then((off) => off());
    };
  }, [key]);
  return key ? items : [];
}
