import { useLayoutEffect, useRef, useState } from "react";
import { flattenFaces } from "@/lib/faces";
import {
  CircleAlert,
  Clock,
  FileText,
  Folder,
  LoaderCircle,
  Reply,
} from "lucide-react";
import { Textarea } from "@/components/ui/textarea";
import { outboxApi } from "@/api/outbox";
import { formatSize } from "@/lib/fileSize";
import { Portrait } from "@/components/shared/OwnCard";
import type { Attachment, Item } from "@/types/outbox";
import type { Contact } from "@/types/session";
import { useSession, useView } from "@/stores/session";
import {
  canEdit,
  canSubmit,
  describe,
  saveText,
  submitItem,
  editError,
  waiting,
} from "@/lib/queueItems";
import "@/styles/features/outbox.css";

export type { Attachment, Item } from "@/types/outbox";

export function McpOrigin() {
  return (
    <>
      <span>来自 MCP · 本次运行有效</span> ·{" "}
    </>
  );
}

export function FileSize({
  file,
}: {
  file: Pick<Attachment, "items" | "size">;
}) {
  return (
    <span className="whitespace-nowrap">
      {file.items ? file.items + " 项 · " : null}
      {formatSize(file.size)}
    </span>
  );
}

function ReplyPreview({ item }: { item: Item }) {
  const original = useView((s) =>
    s.selected === item.key
      ? s.page.messages.find((message) => message.id === item.reply)
      : undefined,
  );
  // 引用可能不在当前页。不要查其它会话，也不要在原消息撤回后回显旧摘录。
  const text =
    original && !original.recalled && item.state !== "changed"
      ? original.transfer?.file.name || flattenFaces(original.text)
      : "";
  return (
    <span className="queue-quote" aria-label="引用消息">
      <Reply size={14} aria-hidden />
      <span className="truncate">{text || "引用消息"}</span>
    </span>
  );
}

export function QueueBody({ item }: { item: Item }) {
  return (
    <>
      {item.reply != null && <ReplyPreview item={item} />}
      <span>{item.body || (item.images ? "[图片]" : "")}</span>
    </>
  );
}

function BubbleBody({ item }: { item: Item }) {
  if (!item.file) return <QueueBody item={item} />;
  return (
    <div className="flex items-center gap-2">
      {item.file.items ? <Folder size={19} /> : <FileText size={19} />}
      <div className="min-w-0">
        <div>{item.body}</div>
        <span className="text-xs text-muted-foreground">
          <FileSize file={item.file} />
        </span>
      </div>
    </div>
  );
}

export function QueuedMessage({
  item,
  person,
  open,
}: {
  item: Item;
  person: Contact;
  open: () => void;
}) {
  const [body, edit] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const running = useRef(false);
  const row = useRef<HTMLDivElement>(null);
  const editable = canEdit(person, item);
  const editing = editable && body !== null;
  const invalid = editing ? editError(item, body) : "";
  const manual = item.state === "manual";
  const retry = (manual || item.state === "failed") && canSubmit(person, item);
  const issue = ["failed", "unknown", "changed"].includes(item.state);
  const Status = issue
    ? CircleAlert
    : item.state === "sending"
      ? LoaderCircle
      : Clock;

  // 窄窗口展开编辑器后，保证保存和取消按钮也在滚动区域内。
  useLayoutEffect(() => {
    if (editing) row.current?.scrollIntoView({ block: "nearest" });
  }, [editing]);

  async function run(action: () => Promise<void>) {
    if (running.current) return;
    running.current = true;
    setBusy(true);
    try {
      await action();
      edit(null);
    } catch (error) {
      useSession.setState({ error: String(error) });
    } finally {
      running.current = false;
      setBusy(false);
    }
  }

  return (
    <div
      ref={row}
      className="line queued-line"
      data-mine="true"
      data-queued-id={item.id}
    >
      <span aria-hidden="true" className="message-face" data-tone="self">
        <Portrait />
      </span>
      <div className="bubble" data-editing={editing}>
        {editing ? (
          <>
            {item.reply != null && <ReplyPreview item={item} />}
            <Textarea
              autoFocus
              aria-label="编辑待发文字"
              value={body}
              rows={2}
              disabled={busy}
              onChange={(e) => edit(e.target.value)}
              onKeyDown={(e) => {
                if (e.key === "Escape" && !e.nativeEvent.isComposing) {
                  e.stopPropagation();
                  edit(null);
                }
              }}
            />
          </>
        ) : (
          <BubbleBody item={item} />
        )}
      </div>
      <small className="flex-wrap justify-end">
        <Status
          size={14}
          aria-hidden
          className={issue ? "text-destructive" : undefined}
        />
        {item.mcp && <McpOrigin />}
        <span className={issue ? "text-destructive" : undefined}>
          {invalid || describe(person, item)}
        </span>
        {editing ? (
          <>
            <button
              className="retry-message"
              disabled={busy}
              onClick={() => edit(null)}
            >
              取消编辑
            </button>
            <button
              className="retry-message"
              disabled={busy || !!invalid}
              onClick={() => void run(() => saveText(person, item, body))}
            >
              保存修改
            </button>
          </>
        ) : (
          <>
            {editable && (
              <button
                className="retry-message"
                aria-label="编辑待发消息"
                disabled={busy}
                onClick={() => edit(item.body)}
              >
                编辑
              </button>
            )}
            {retry && (
              <button
                className="retry-message"
                disabled={busy}
                aria-label={manual ? "发送待发消息" : "重试待发消息"}
                onClick={() => void run(() => submitItem(person, item))}
              >
                {manual ? "发送" : "重试"}
              </button>
            )}
            {waiting(item) ? (
              <button
                className="retry-message"
                aria-label={item.file ? "取消待发附件" : "取消待发消息"}
                disabled={busy}
                onClick={() =>
                  void run(() =>
                    outboxApi.cancel({ key: item.key, id: item.id }),
                  )
                }
              >
                取消
              </button>
            ) : (
              item.state !== "sending" && (
                <button
                  className="retry-message"
                  disabled={busy}
                  onClick={open}
                >
                  查看
                </button>
              )
            )}
          </>
        )}
      </small>
    </div>
  );
}
