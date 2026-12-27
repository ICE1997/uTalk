import {
  useCallback,
  useEffect,
  useEffectEvent,
  useRef,
  useState,
} from "react";
import { invoke, isTauri } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { useSecurity } from "./privacy";

export type McpDraft = {
  id: string;
  kind?: string;
  due_at?: number | null;
  client: string;
  key: string;
  name: string;
  address: string;
  protocol: string;
  text: string;
  quote: string | null;
  source: number | null;
  group?: boolean;
  member_count?: number;
  mentions?: string[];
  attachment?: {
    name: string;
    size: number;
    kind: "image" | "file";
    path: string;
  } | null;
  deliveries?: {
    id: string;
    name: string;
    status: string;
    retryable: boolean;
  }[];
  actions?: { at: number; action: string }[];
  error?: string | null;
  created_at: number;
  expires_at: number;
  status:
    | "pending"
    | "sending"
    | "sent"
    | "delivered"
    | "accepted"
    | "failed"
    | "partial"
    | "rejected"
    | "cancelled"
    | "expired";
};

export function pending(draft: McpDraft, now: number) {
  return draft.status === "pending" && draft.expires_at > now;
}

// Owned by the unlocked App. No draft bodies or edited messages enter persistent state.
export function useMcpDrafts(open: boolean, fromTray: () => void) {
  const [rows, update] = useState<McpDraft[]>([]);
  const [now, tick] = useState(Date.now);
  const [error, report] = useState("");
  const generation = useRef(0);
  const openTray = useEffectEvent(fromTray);
  const refresh = useCallback(async () => {
    if (!isTauri() || useSecurity.getState().locked !== false) return;
    const request = ++generation.current;
    try {
      const items = await invoke<McpDraft[]>("mcp_drafts");
      if (
        request === generation.current &&
        useSecurity.getState().locked === false
      ) {
        update(items);
        tick(Date.now());
        report("");
      }
    } catch (e) {
      if (request === generation.current) report(String(e));
    }
  }, []);
  useEffect(() => {
    if (!isTauri()) return;
    let live = true;
    const changed = () => {
      if (live) void refresh();
    };
    const listeners = [
      listen("mcp-drafts", changed),
      listen("mcp-open-drafts", () => {
        if (live && useSecurity.getState().locked === false) openTray();
      }),
    ];
    void Promise.all(listeners)
      .then(changed)
      .catch((e) => {
        if (live) report(String(e));
      });
    window.addEventListener("focus", changed);
    return () => {
      live = false;
      generation.current++;
      window.removeEventListener("focus", changed);
      for (const result of listeners)
        void result.then((stop) => stop()).catch(() => {});
    };
  }, [refresh]);
  useEffect(() => {
    if (!open) return;
    void refresh();
    const timer = setInterval(refresh, 10000);
    return () => clearInterval(timer);
  }, [open, refresh]);

  // Refresh the badge when the next pending draft expires, even in a hidden window.
  const active = rows.filter((d) => pending(d, now));
  const expiry = active.reduce(
    (time, d) => Math.min(time, d.expires_at),
    Infinity,
  );
  useEffect(() => {
    if (!Number.isFinite(expiry)) return;
    const timer = setTimeout(
      () => {
        tick(Date.now());
        void refresh();
      },
      Math.max(0, expiry - Date.now()) + 50,
    );
    return () => clearTimeout(timer);
  }, [expiry, refresh]);
  const first = active[0]?.id;
  const [toast, show] = useState("");
  const seen = useRef(new Set<string>());
  useEffect(() => {
    if (first && !seen.current.has(first) && !open) show(first);
    seen.current = new Set(rows.map((d) => d.id));
  }, [first, open, rows]);
  useEffect(() => {
    if (!toast) return;
    if (open || toast !== first) {
      show("");
      return;
    }
    const timer = setTimeout(() => show(""), 9000);
    return () => clearTimeout(timer);
  }, [toast, first, open]);

  return {
    rows,
    error,
    refresh,
    count: active.length,
    toast: !!toast && toast === first,
    dismiss: () => show(""),
  };
}
