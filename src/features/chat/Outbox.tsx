import { outboxApi } from "@/api/outbox";
import { desktopEvents } from "@/api/events";
import { useState, useEffect, useCallback, useRef } from "react";
import {
  Clock3,
  Trash2,
  Pencil,
  Send,
  FileText,
  ImageIcon,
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
import { displayName } from "@/stores/session";
import { QueueBody, FileSize, type Item, McpOrigin } from "./QueuedTexts";
import {
  canEdit,
  canSubmit,
  describe,
  nextRefresh,
  orderedItems,
  saveText,
  submitItem,
  usedQueueSlots,
  editError,
  waiting as isWaiting,
} from "@/lib/queueItems";
export { describe, ready } from "@/lib/queueItems";
export type { Item } from "@/types/outbox";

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
  const waiting = items.filter(isWaiting);
  const edited = items.find((i) => i.id === editing && canEdit(person, i));
  const invalid = edited ? editError(edited, body) : "";
  const working = useRef(false);
  const serial = useRef(0);
  const load = useCallback(async () => {
    const request = ++serial.current;
    try {
      const rows = await outboxApi.texts({ key });
      if (request === serial.current)
        setItems(orderedItems(rows.filter((i) => i.key === key)));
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
    const delay = nextRefresh(items);
    if (delay == null) return;
    const id = window.setTimeout(() => void load(), delay);
    return () => window.clearTimeout(id);
  }, [items, load]);
  function start(item?: Item) {
    edit(item?.id ?? null);
    setBody(item?.body ?? "");
    setError("");
    setCancel([]);
  }
  async function update(submit: () => Promise<unknown>, reset = true) {
    if (working.current) return;
    working.current = true;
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
      working.current = false;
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
            <span className="queue-count">{usedQueueSlots(items)} / 32</span>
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
                : item.images
                  ? ImageIcon
                  : MessageSquareText;
              return (
                <li
                  key={item.id}
                  className="queue-row"
                  data-queued-id={item.id}
                >
                  <span className="queue-kind">
                    <Icon />
                  </span>
                  <div className="min-w-0 flex-1">
                    <div className="queue-name">
                      <QueueBody item={item} />
                    </div>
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
                      ["waiting", "manual", "failed"].includes(item.state)
                        ? " · " +
                          new Date(item.expires * 1000).toLocaleString() +
                          " 到期"
                        : ""}
                    </small>
                  </div>
                  {canEdit(person, item) && (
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
                  {person && canSubmit(person, item) && (
                    <Button
                      variant="ghost"
                      size="icon"
                      disabled={busy || !!edited}
                      aria-label="立即发送"
                      title="立即发送"
                      onClick={() =>
                        void update(() => submitItem(person, item))
                      }
                    >
                      <Send />
                    </Button>
                  )}
                  <Button
                    size="icon"
                    variant="ghost"
                    disabled={busy || item.state === "sending"}
                    aria-label={isWaiting(item) ? "取消待发送" : "移除记录"}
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
                disabled={busy || !!edited}
                onClick={() => setCancel(waiting.map((i) => i.id))}
              >
                批量取消待发送（{waiting.length}）
              </Button>
            )
          ))}
        {person && edited && (
          <Textarea
            aria-label="待发送文字"
            value={body}
            disabled={busy}
            onChange={(e) => setBody(e.target.value)}
          />
        )}
        {(invalid || error) && (
          <p role="alert" className="text-sm text-destructive">
            {invalid || error}
          </p>
        )}
        <DialogFooter>
          <Button variant="outline" onClick={close}>
            关闭
          </Button>
          {person && edited && (
            <>
              <Button variant="outline" disabled={busy} onClick={() => start()}>
                取消编辑
              </Button>
              <Button
                disabled={busy || !!invalid}
                onClick={() =>
                  void update(() => saveText(person, edited, body))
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
