import { outboxApi } from "@/api/outbox";
import { desktopEvents } from "@/api/events";
import { useState, useEffect, useCallback, useRef } from "react";
import {
  Clock3,
  Trash2,
  Pencil,
  Send,
  FileText,
  Folder,
  MessageSquareText,
} from "lucide-react";
import { Button } from "@/components/ui/button";
import { Textarea } from "@/components/ui/textarea";
import {
  Dialog,
  DialogContent,
  DialogTitle,
  DialogHeader,
  DialogDescription,
  DialogFooter,
} from "@/components/ui/dialog";
import type { Contact } from "@/types/session";
import { displayName, peerInfo } from "@/stores/session";
import "@/outbox.css";
import { describe, ready, FileSize, type Item, McpOrigin } from "./QueuedTexts";
export { describe, ready, type Item } from "./QueuedTexts";

// An older queue can outlive its contact. Its thread key permits cancellation
// only and must never be used to reconstruct a recipient for sending.
type Recipient =
  | { person: Contact; missingKey?: never }
  | { person?: never; missingKey: string };

export default function Outbox({
  person,
  missingKey,
  close,
}: Recipient & { close: () => void }) {
  const key = person ? person.key : missingKey;
  const [items, setItems] = useState<Item[]>([]);
  const [body, setBody] = useState("");
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);
  const [editing, edit] = useState<number | null>(null);
  const [cancel, setCancel] = useState<number[]>([]);
  const waiting = items.filter(
    (i) => i.state === "waiting" || i.state === "manual",
  );
  const edited = waiting.find((i) => i.id === editing && !i.mcp && !i.file);
  const serial = useRef(0);
  const load = useCallback(async () => {
    const request = ++serial.current;
    try {
      const rows = await outboxApi.texts({ key });
      if (request === serial.current) setItems(rows);
    } catch (e) {
      if (request === serial.current) setError(String(e));
    }
  }, [key]);
  useEffect(() => {
    const sub = desktopEvents.outbox((e) => {
      if (e.payload === key) void load();
    });
    void load();
    return () => {
      serial.current++;
      void sub.then((off) => off());
    };
  }, [key, load]);
  useEffect(() => {
    const times = waiting.map((i) => i.expires).filter((x): x is number => !!x);
    if (!times.length) return;
    const id = window.setTimeout(
      () => void load(),
      Math.max(1000, Math.min(...times) * 1000 - Date.now() + 100),
    );
    return () => window.clearTimeout(id);
  }, [items, load]);
  function start(item?: Item) {
    edit(item?.id ?? null);
    setBody(item?.body ?? "");
    setError("");
    setCancel([]);
  }
  async function update(submit: () => Promise<unknown>, reset = true) {
    setError("");
    setBusy(true);
    try {
      await submit();
      if (reset) start();
      setCancel([]);
    } catch (e) {
      setError(String(e));
    } finally {
      await load();
      setBusy(false);
    }
  }
  return (
    <Dialog
      open
      onOpenChange={(v) => {
        if (!v) close();
      }}
    >
      <DialogContent className="outbox-dialog">
        <DialogHeader>
          <DialogTitle className="flex gap-2 items-center">
            <Clock3 className="text-primary size-5" />
            待发送消息
            <span className="queue-count">{items.length} / 32</span>
          </DialogTitle>
          <DialogDescription>
            {person ? (
              <>
                {displayName(person)}
                {person.nwt_uid
                  ? " · 内网通身份未经验证，请勿发送敏感内容。"
                  : ""}
              </>
            ) : (
              "原联系人不可用，仅可查看或取消。"
            )}
          </DialogDescription>
        </DialogHeader>
        {items.length === 0 ? (
          <p className="queue-empty">暂无待发送消息</p>
        ) : (
          <ul className="queue-list" aria-label="待发送列表">
            {items.map((item) => {
              const Icon = item.file
                ? item.file.items
                  ? Folder
                  : FileText
                : MessageSquareText;
              return (
                <li key={item.id} className="queue-row">
                  <span className="queue-kind">
                    <Icon />
                  </span>
                  <div className="min-w-0 flex-1">
                    <div className="queue-name">{item.body}</div>
                    <small
                      className={
                        ["changed", "failed", "unknown"].includes(item.state)
                          ? "text-destructive"
                          : "text-muted-foreground"
                      }
                    >
                      {item.file && (
                        <>
                          <FileSize file={item.file} /> ·{" "}
                        </>
                      )}
                      {item.mcp && <McpOrigin />}
                      {describe(person, item)}
                      {item.expires &&
                      !["expired", "sending"].includes(item.state)
                        ? " · " +
                          new Date(item.expires * 1000).toLocaleString() +
                          " 到期"
                        : ""}
                    </small>
                  </div>
                  {person &&
                    !item.mcp &&
                    !item.file &&
                    ["manual", "waiting"].includes(item.state) &&
                    !person.changed && (
                      <Button
                        variant="ghost"
                        size="icon"
                        aria-label="编辑待发送"
                        disabled={busy}
                        onClick={() => start(item)}
                      >
                        <Pencil />
                      </Button>
                    )}
                  {person &&
                    !item.mcp &&
                    ready(person, item) &&
                    ["manual", "waiting", "failed"].includes(item.state) && (
                      <Button
                        variant="ghost"
                        size="icon"
                        disabled={busy || !!edited}
                        aria-label="立即发送"
                        title="立即发送"
                        onClick={() =>
                          void update(
                            () =>
                              outboxApi.submit({
                                key,
                                peer: peerInfo(person),
                                id: item.id,
                              }),
                            item.id === editing,
                          )
                        }
                      >
                        <Send />
                      </Button>
                    )}
                  <Button
                    size="icon"
                    variant="ghost"
                    disabled={busy || item.state === "sending"}
                    aria-label={
                      ["waiting", "manual"].includes(item.state)
                        ? "取消待发送"
                        : "移除记录"
                    }
                    onClick={() =>
                      void update(
                        () => outboxApi.cancel({ key, id: item.id }),
                        item.id === editing,
                      )
                    }
                  >
                    <Trash2 />
                  </Button>
                </li>
              );
            })}
          </ul>
        )}
        {person &&
          (cancel.length > 0 ? (
            <div className="flex items-center gap-2 text-sm">
              取消选中的 {cancel.length} 项待发送任务？
              <Button variant="outline" size="sm" onClick={() => setCancel([])}>
                返回
              </Button>
              <Button
                disabled={busy}
                size="sm"
                variant="destructive"
                onClick={() =>
                  void update(() => outboxApi.cancelTexts({ key, ids: cancel }))
                }
              >
                确认取消
              </Button>
            </div>
          ) : (
            waiting.length > 1 && (
              <Button
                variant="outline"
                size="sm"
                disabled={busy}
                onClick={() => setCancel(waiting.map((i) => i.id))}
              >
                批量取消待发送（{waiting.length}）
              </Button>
            )
          ))}
        {person && edited && !person.changed && (
          <Textarea
            aria-label="待发送文字"
            value={body}
            disabled={busy}
            onChange={(e) => setBody(e.target.value)}
          />
        )}
        {error && (
          <p role="alert" className="text-sm text-destructive">
            {error}
          </p>
        )}
        <DialogFooter>
          <Button variant="outline" onClick={close}>
            关闭
          </Button>
          {person && edited && !person.changed && (
            <>
              <Button variant="outline" disabled={busy} onClick={() => start()}>
                取消编辑
              </Button>
              <Button
                disabled={
                  busy || !body.trim() || Array.from(body).length > 4096
                }
                onClick={() =>
                  void update(() =>
                    outboxApi.enqueueText({
                      key,
                      peer: peerInfo(person),
                      text: body,
                      schedule: {
                        id: edited.id,
                        manual: edited.state === "manual",
                        ttl: null,
                      },
                    }),
                  )
                }
              >
                保存修改
              </Button>
            </>
          )}
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}
