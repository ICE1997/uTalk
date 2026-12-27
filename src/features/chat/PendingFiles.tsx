import { outboxApi } from "@/api/outbox";
import { desktopEvents } from "@/api/events";
import { memo, useState, useEffect, useCallback, useRef, useMemo } from "react";
import { isTauri } from "@tauri-apps/api/core";
import { useDialogFocus } from "@/hooks/useDialogFocus";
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
import { useSession, displayName } from "@/stores/session";
import type { Item } from "@/types/outbox";
import type { Filter } from "@/types/transfers";
import {
  describe,
  canSubmit,
  nextRefresh,
  orderedItems,
  submitItem,
  waiting as waitingToSend,
} from "./queueItems";
import { formatSize } from "@/features/transfers/Transfers";

export function usePendingFiles(f: Filter) {
  const [rows, set] = useState<Item[]>([]);
  const [error, report] = useState("");
  const serial = useRef(0);
  const load = useCallback(async () => {
    const id = ++serial.current;
    try {
      const data = await outboxApi.files();
      if (serial.current === id) {
        set(
          orderedItems(
            data.filter((item) => !!item.file && item.state !== "sending"),
          ),
        );
        report("");
      }
    } catch (e) {
      if (serial.current === id) report(String(e));
    }
  }, []);
  const enabled = f.outgoing !== false;
  useEffect(() => {
    if (!enabled || !isTauri()) return;
    let live = true;
    let frame = 0;
    const sub = desktopEvents.outbox(() => {
      if (!live || frame) return;
      frame = requestAnimationFrame(() => {
        frame = 0;
        void load();
      });
    });
    void sub
      .then(() => {
        if (live) void load();
      })
      .catch((e) => {
        if (live) report(String(e));
      });
    return () => {
      live = false;
      cancelAnimationFrame(frame);
      serial.current++;
      void sub.then((off) => off()).catch(() => {});
    };
  }, [enabled, load]);
  useEffect(() => {
    if (!enabled) return;
    const delay = nextRefresh(rows);
    if (delay == null) return;
    const id = window.setTimeout(() => void load(), delay);
    return () => clearTimeout(id);
  }, [enabled, load, rows]);
  const items = useMemo(() => {
    if (!enabled) return [];
    const query = f.query.toLowerCase();
    return rows.filter(
      (i) =>
        (!f.key || f.key === i.key) &&
        (!query || i.body.toLowerCase().includes(query)) &&
        (!f.images || (!i.file?.items && /\.(png|jpe?g|webp)$/i.test(i.body))),
    );
  }, [enabled, f.key, f.query, f.images, rows]);
  return useMemo(() => ({ items, error, load }), [items, error, load]);
}

export const PendingFiles = memo(function PendingFiles({
  queue,
}: {
  queue: ReturnType<typeof usePendingFiles>;
}) {
  const peers = useSession((s) => s.peers);
  const focus = useDialogFocus();
  const [checked, check] = useState<number[]>([]);
  const [confirm, ask] = useState<Item[]>([]);
  const [busy, lock] = useState(false);
  const running = useRef(false);
  const [error, report] = useState("");
  const waiting = useMemo(
    () => queue.items.filter(waitingToSend),
    [queue.items],
  );
  const picked =
    waiting.length > 1
      ? waiting.filter((item) => checked.includes(item.id))
      : [];
  async function run(items: Item[], send = false) {
    if (running.current) return;
    running.current = true;
    lock(true);
    report("");
    try {
      for (const i of items) {
        if (send) {
          const person = peers[i.key];
          if (!person) throw Error("联系人不可用");
          await submitItem(person, i);
        } else await outboxApi.cancel({ key: i.key, id: i.id });
      }
    } catch (e) {
      report(String(e));
    } finally {
      ask([]);
      check([]);
      await queue.load();
      running.current = false;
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
              待发附件 · {queue.items.length}
            </span>
            {picked.length > 0 && (
              <div className="flex items-center gap-2">
                <label className="flex items-center gap-1 text-xs">
                  <input
                    type="checkbox"
                    aria-label="全选待发附件"
                    disabled={busy}
                    checked={picked.length === waiting.length}
                    onChange={(e) =>
                      check(
                        e.target.checked ? waiting.map((item) => item.id) : [],
                      )
                    }
                  />
                  全选
                </label>
                <Button
                  size="sm"
                  variant="ghost"
                  disabled={busy}
                  onClick={() => {
                    focus.release();
                    ask(picked);
                  }}
                >
                  批量取消待发（{picked.length}）
                </Button>
              </div>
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
                {waiting.length > 1 && waitingToSend(i) && (
                  <input
                    type="checkbox"
                    aria-label={"选择待发 " + i.body}
                    disabled={busy}
                    checked={checked.includes(i.id)}
                    onChange={(e) =>
                      check(
                        e.target.checked
                          ? [...checked, i.id]
                          : checked.filter((id) => id !== i.id),
                      )
                    }
                  />
                )}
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
                {canSubmit(p, i) && (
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
                  {waitingToSend(i) ? "取消待发" : "移除记录"}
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
});
