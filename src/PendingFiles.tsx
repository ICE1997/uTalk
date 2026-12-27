import { useState, useEffect, useCallback, useRef } from "react";
import { invoke, isTauri } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { useDialogFocus } from "./useDialogFocus";
import { Clock3, Folder, FileText } from "lucide-react";
import { Button } from "@/components/ui/button";
import {
  Dialog,
  DialogContent,
  DialogTitle,
  DialogDescription,
  DialogHeader,
  DialogFooter,
} from "@/components/ui/dialog";
import { useSession, displayName, peerInfo } from "./session";
import { describe, ready, type Item } from "./Outbox";
import { formatSize } from "./Transfers";

type Filter = {
  key?: string;
  status: string;
  images: boolean;
  outgoing?: boolean;
  query: string;
};
export function usePendingFiles(f: Filter) {
  const [rows, set] = useState<Item[]>([]);
  const [error, report] = useState("");
  const serial = useRef(0);
  const load = useCallback(async () => {
    const id = ++serial.current;
    try {
      const data = await invoke<Item[]>("all_queued");
      if (serial.current === id) {
        set(data.filter((i) => i.file && i.state !== "sending"));
        report("");
      }
    } catch (e) {
      if (serial.current === id) report(String(e));
    }
  }, []);
  const enabled =
    !f.images &&
    f.outgoing !== false &&
    ["all", "offline", "failed", "interrupted"].includes(f.status);
  useEffect(() => {
    if (!enabled || !isTauri()) return;
    const sub = listen<string>("utalk-outbox", () => void load());
    void load();
    return () => {
      serial.current++;
      void sub.then((off) => off());
    };
  }, [enabled, load]);
  useEffect(() => {
    const times = rows
      .filter((i) => i.state === "waiting" || i.state === "manual")
      .flatMap((i) => (i.expires ? [i.expires] : []));
    if (!times.length) return;
    const id = window.setTimeout(
      () => void load(),
      Math.min(
        2147483647,
        Math.max(1000, Math.min(...times) * 1000 - Date.now() + 100),
      ),
    );
    return () => clearTimeout(id);
  }, [load, rows]);
  const items = rows.filter(
    (i) =>
      enabled &&
      (!f.key || f.key === i.key) &&
      i.body.toLowerCase().includes(f.query.toLowerCase()) &&
      (f.status === "all" ||
        (f.status === "offline" && i.state === "waiting") ||
        (f.status === "interrupted" &&
          i.state === "waiting" &&
          !!i.file?.attempts) ||
        (f.status === "failed" &&
          ["failed", "unknown", "changed", "expired"].includes(i.state))),
  );
  return { items, error, load };
}

export function PendingFiles({
  queue,
}: {
  queue: ReturnType<typeof usePendingFiles>;
}) {
  const peers = useSession((s) => s.peers);
  const focus = useDialogFocus();
  const [confirm, ask] = useState<Item[]>([]);
  const [busy, lock] = useState(false);
  const [error, report] = useState("");
  const waiting = queue.items.filter((i) =>
    ["waiting", "manual"].includes(i.state),
  );
  async function run(items: Item[], send = false) {
    lock(true);
    report("");
    try {
      for (const i of items) {
        if (send) {
          const p = useSession.getState().peers[i.key];
          if (!p || !ready(p, i)) throw Error("联系人状态已变化，请重新确认");
          await invoke("submit_queued", {
            key: i.key,
            id: i.id,
            peer: peerInfo(p),
          });
        } else await invoke("cancel_queued", { key: i.key, id: i.id });
      }
    } catch (e) {
      report(String(e));
    } finally {
      ask([]);
      await queue.load();
      lock(false);
    }
  }
  return (
    <>
      {(queue.error || error) && (
        <p role="alert" className="file-error">
          {queue.error || error}
        </p>
      )}
      {!!queue.items.length && (
        <div className="pending-block">
          <div className="flex justify-between items-center text-sm font-medium">
            <span className="flex items-center gap-2">
              <Clock3 size={15} />
              单聊待发附件 · {queue.items.length}
            </span>
            {waiting.length > 1 && (
              <Button
                size="sm"
                variant="ghost"
                disabled={busy}
                onClick={() => {
                  focus.release();
                  ask(waiting);
                }}
              >
                批量取消待发（{waiting.length}）
              </Button>
            )}
          </div>
          {queue.items.map((i) => {
            const p = peers[i.key];
            const Icon = i.file?.items ? Folder : FileText;
            return (
              <div
                key={i.id}
                className="flex items-center gap-2 border-t mt-2 pt-2"
              >
                <Icon className="size-5 text-primary" />
                <div className="flex-1 min-w-0 text-sm">
                  <div className="truncate" title={i.body}>
                    {i.body}
                  </div>
                  <small className="text-muted-foreground block break-all">
                    {p ? displayName(p) : "离线联系人"} ·{" "}
                    {formatSize(i.file!.size)} · {describe(p, i)}
                  </small>
                </div>
                {ready(p, i) &&
                  ["waiting", "manual", "failed"].includes(i.state) && (
                    <Button
                      variant="outline"
                      size="sm"
                      disabled={busy}
                      onClick={() => void run([i], true)}
                    >
                      立即发送
                    </Button>
                  )}
                <Button
                  variant="ghost"
                  size="sm"
                  disabled={busy}
                  onClick={() => {
                    focus.release();
                    ask([i]);
                  }}
                >
                  {waiting.includes(i) ? "取消待发" : "移除记录"}
                </Button>
              </div>
            );
          })}
        </div>
      )}
      <Dialog
        open={confirm.length > 0}
        onOpenChange={(open) => {
          if (!open) ask([]);
        }}
      >
        <DialogContent finalFocus={focus.opener}>
          <DialogHeader>
            <DialogTitle>移除待发附件（{confirm.length}）</DialogTitle>
            <DialogDescription>
              停止后续投递，保留本机源文件。
            </DialogDescription>
          </DialogHeader>
          <ul className="text-sm max-h-[35vh] overflow-auto break-all">
            {confirm.map((i) => (
              <li key={i.id}>
                {peers[i.key] ? displayName(peers[i.key]) : "离线联系人"} ·{" "}
                {i.body}
              </li>
            ))}
          </ul>
          <DialogFooter>
            <Button variant="outline" disabled={busy} onClick={() => ask([])}>
              返回
            </Button>
            <Button
              disabled={busy}
              variant="destructive"
              onClick={() => void run(confirm)}
            >
              确认移除
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>
    </>
  );
}
