import { ForwardDialog } from "./ForwardDialog";
import { usePersonal } from "./personal";
import { useState, useRef, useEffect, type ReactNode } from "react";
import { isImage } from "./ImagePreview";
import { invoke } from "@tauri-apps/api/core";
import {
  Pin,
  Bell,
  ImageDown,
  Copy,
  Undo2,
  SmilePlus,
  Reply,
  Forward,
  Star,
  CheckSquare,
  Trash2,
  FileDown,
  BellOff,
  Mail,
  Clock3,
  EyeOff,
  X,
} from "lucide-react";
import {
  Dialog,
  DialogContent,
  DialogHeader,
  DialogTitle,
  DialogDescription,
  DialogFooter,
} from "@/components/ui/dialog";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import {
  displayName,
  inProgress,
  useSession,
  type Contact,
  type Message,
} from "./session";

export type Action =
  | "recall"
  | "cancel"
  | "sticker"
  | "reply"
  | "copy"
  | "pin"
  | "remind"
  | "forward"
  | "star"
  | "select"
  | "delete"
  | "hide"
  | "clear"
  | "export"
  | "outbox"
  | "unread"
  | "images"
  | "mute";
export type MenuAt = { x: number; y: number; message?: Message };
export type Prompt = {
  action: "recall" | "delete" | "forward" | "hide" | "clear" | "export";
  items: Message[];
  through: number;
};
export type Act = (action: Action, items: Message[]) => void;

export function mayRecall(m: Message, nativeRoom = false) {
  return (
    !m.recalled &&
    !!m.status &&
    (!nativeRoom ||
      m.details?.deliveries.some((d) => d.status === "sent" || !!d.uid)) &&
    (!m.transfer ||
      (!m.details &&
        m.transfer.file.image &&
        !m.transfer.folder &&
        !!m.transfer.classic_document &&
        m.device?.startsWith("nwt:") &&
        m.device.split(":")[2] === m.transfer.classic_document) ||
      (nativeRoom &&
        !!m.transfer.classic_document &&
        m.transfer.classic_document ===
          (m.details?.document ?? m.details?.id))) &&
    !!(m.device || m.details) &&
    Date.now() - m.at < 120000
  );
}

export function Popup({
  nativeRoom,
  images,
  outbox,
  at,
  act,
  close,
  muted,
}: {
  nativeRoom?: boolean;
  images?: boolean;
  outbox?: boolean;
  at: MenuAt;
  act: Act;
  close: () => void;
  muted: boolean;
}) {
  const ref = useRef<HTMLDivElement>(null);
  const m = at.message;
  const marked = usePersonal((s) =>
    s.marks.find((row) => !row.action && row.id === m?.id),
  );
  useEffect(() => {
    const el = ref.current!;
    el.style.top =
      Math.max(6, Math.min(at.y, innerHeight - el.offsetHeight - 8)) + "px";
    el.style.left =
      Math.max(6, Math.min(at.x, innerWidth - el.offsetWidth - 8)) + "px";
    el.querySelector("button")?.focus({ preventScroll: true });
    function outside(ev: Event) {
      if (!el.contains(ev.target as Node)) close();
    }
    document.addEventListener("pointerdown", outside, true);
    document.addEventListener("focusin", outside);
    window.addEventListener("resize", close);
    return () => {
      document.removeEventListener("pointerdown", outside, true);
      document.removeEventListener("focusin", outside);
      window.removeEventListener("resize", close);
    };
  }, [at, close]);
  function entry(id: Action, label: string, icon: ReactNode, disabled = false) {
    return (
      <button
        role="menuitem"
        type="button"
        className={id === "delete" || id === "clear" ? "danger" : ""}
        disabled={disabled}
        onClick={() => act(id, m ? [m] : [])}
      >
        {icon}
        {label}
      </button>
    );
  }
  return (
    <div
      className="chat-menu"
      role="menu"
      ref={ref}
      onKeyDown={(e) => {
        if (e.key === "Escape") close();
        if (e.key === "ArrowDown" || e.key === "ArrowUp") {
          e.preventDefault();
          const items = Array.from(
            e.currentTarget.querySelectorAll<HTMLButtonElement>(
              "button:enabled",
            ),
          );
          items[
            (items.indexOf(document.activeElement as HTMLButtonElement) +
              (e.key === "ArrowDown" ? 1 : -1) +
              items.length) %
              items.length
          ]?.focus();
        }
      }}
    >
      {m?.recalled ? (
        entry("delete", "删除", <Trash2 />)
      ) : m ? (
        <>
          {entry("copy", m.transfer ? "复制文件名" : "复制", <Copy />)}
          {entry("reply", "引用", <Reply />)}
          {entry(
            "forward",
            "转发",
            <Forward />,
            !!m.transfer &&
              (!!m.transfer.folder || m.transfer.stage !== "completed"),
          )}
          {m.transfer?.stage === "completed" &&
            isImage(m.transfer) &&
            entry("sticker", "收藏为表情", <SmilePlus />)}
          {mayRecall(m, nativeRoom) && entry("recall", "撤回", <Undo2 />)}
          {m.transfer?.outgoing &&
            !m.details &&
            !m.transfer.file.image &&
            inProgress(m.transfer) &&
            entry(
              "cancel",
              m.transfer.folder ? "取消发送文件夹" : "取消发送文件",
              <X />,
            )}
          {entry("star", m.starred ? "取消收藏" : "收藏", <Star />)}
          {entry("pin", marked?.pinned ? "取消置顶" : "个人置顶", <Pin />)}
          {entry("remind", marked?.due ? "修改提醒" : "稍后提醒", <Bell />)}
          {entry("select", "多选", <CheckSquare />)}
          <hr />
          {entry("delete", "删除", <Trash2 />)}
        </>
      ) : (
        <>
          {images && entry("images", "图片自动接收", <ImageDown />)}
          {outbox && entry("outbox", "待发送消息", <Clock3 />)}
          {entry("unread", "标记未读", <Mail />)}
          {entry("mute", muted ? "关闭免打扰" : "消息免打扰", <BellOff />)}
          {entry("export", "导出聊天记录", <FileDown />)}
          {entry("hide", "移除会话", <EyeOff />)}
          <hr />
          {entry("clear", "清空聊天记录", <Trash2 />)}
        </>
      )}
    </div>
  );
}

export function ImagePolicy({
  thread,
  scope,
  close,
}: {
  thread: string;
  scope: string;
  close: () => void;
}) {
  const [value, setValue] = useState<number>();
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  useEffect(() => {
    let alive = true;
    invoke<number>("image_policy", { key: thread, scope })
      .then((n) => {
        if (alive) setValue(n);
      })
      .catch((e) => {
        if (alive) setError(String(e));
      });
    return () => {
      alive = false;
    };
  }, [thread, scope]);
  async function save() {
    setBusy(true);
    try {
      await invoke("image_policy", { key: thread, scope, mib: value });
      close();
    } catch (e) {
      setError(String(e));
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
      <DialogContent>
        <DialogHeader>
          <DialogTitle>图片自动接收</DialogTitle>
          <DialogDescription>
            仅对当前
            {scope.startsWith("nwt:") ? "群的所有成员" : "联系人的这台设备"}
            生效。请只为可信来源开启，内网通的设备标识未经身份验证。
          </DialogDescription>
        </DialogHeader>
        <label className="flex items-center justify-between gap-2 text-sm">
          单张图片上限
          <select
            className="rounded-md border bg-background px-3 py-2"
            aria-label="单张图片上限"
            value={value ?? 0}
            disabled={busy || value === undefined}
            onChange={(e) => setValue(Number(e.target.value))}
          >
            <option value={0}>关闭，手动接收</option>
            {[1, 2, 4, 8, 16].map((n) => (
              <option key={n} value={n}>
                {n} MiB
              </option>
            ))}
          </select>
        </label>
        <p className="hint">
          仅自动接收原生聊天图片，保存到文件接收目录。超限时停止下载，可能需要对方重发。普通文件和文件夹仍需手动接收。
        </p>
        {error && <p role="alert">{error}</p>}
        <DialogFooter>
          <Button variant="outline" onClick={close}>
            取消
          </Button>
          <Button disabled={busy || value === undefined} onClick={save}>
            保存设置
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}

export function SelectionBar({
  items,
  act,
  close,
}: {
  items: Message[];
  act: Act;
  close: () => void;
}) {
  const bar = useRef<HTMLElement>(null);
  useEffect(() => {
    const shortcut = (e: KeyboardEvent) => {
      if (
        e.isComposing ||
        document.querySelector(
          '[role="dialog"]:not([data-closed]),[role="menu"]',
        ) ||
        (e.target instanceof Element &&
          e.target.closest("input,textarea,[contenteditable=true]"))
      )
        return;
      if (e.key === "Escape") {
        e.preventDefault();
        close();
      }
      if (
        (e.ctrlKey || e.metaKey) &&
        e.shiftKey &&
        e.key.toLowerCase() === "f"
      ) {
        e.preventDefault();
        bar.current
          ?.querySelector<HTMLButtonElement>("[data-forward]")
          ?.click();
      }
    };
    window.addEventListener("keydown", shortcut);
    return () => window.removeEventListener("keydown", shortcut);
  }, [close]);
  return (
    <section ref={bar} className="selection-bar">
      <span>已选 {items.length} / 20</span>
      <small className="selection-tips">
        Shift 连选 · Ctrl + Shift + F 转发 · Esc 退出
      </small>
      <Button
        size="sm"
        variant="ghost"
        disabled={!items.length}
        onClick={() => act("copy", items)}
      >
        复制
      </Button>
      <Button
        size="sm"
        variant="ghost"
        disabled={!items.length}
        onClick={() => act("star", items)}
      >
        {items.length > 0 && items.every((m) => m.starred)
          ? "取消收藏"
          : "收藏"}
      </Button>
      <Button
        size="sm"
        variant="ghost"
        disabled={
          !items.length ||
          items.some(
            (m) =>
              m.transfer &&
              (!!m.transfer.folder || m.transfer.stage !== "completed"),
          )
        }
        data-forward=""
        title="转发（Ctrl + Shift + F）"
        onClick={() => act("forward", items)}
      >
        转发
      </Button>
      <Button
        size="sm"
        variant="ghost"
        disabled={!items.length}
        onClick={() => act("delete", items)}
      >
        删除
      </Button>
      <Button
        variant="ghost"
        size="icon-sm"
        title="退出多选（Esc）"
        aria-label="退出多选"
        onClick={close}
      >
        <X />
      </Button>
    </section>
  );
}

const titles = {
  recall: "撤回消息",
  delete: "删除消息",
  clear: "清空聊天记录",
  hide: "移除会话",
  export: "导出聊天记录",
};
const localDate = (date: string, next = false) => {
  const d = new Date(date + "T00:00:00");
  if (next) d.setDate(d.getDate() + 1);
  return d.getTime();
};
function describe(m: Message) {
  const file = m.transfer;
  return file ? file.path?.split(/[\\/]/).pop() || file.file.name : m.text;
}

export function ConfirmAction({
  prompt,
  person,
  close,
}: {
  prompt: Prompt;
  person: Contact;
  close: () => void;
}) {
  const { action, items, through } = prompt;
  const manage = useSession((s) => s.manage);
  const [start, setStart] = useState("");
  const [end, setEnd] = useState("");
  const [html, setHtml] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const [result, setResult] = useState("");
  const name = displayName(person);
  const dangerous = action === "clear" || action === "delete";
  if (action === "forward")
    return <ForwardDialog person={person} items={items} close={close} />;
  async function confirm() {
    if (action === "forward") return;
    setBusy(true);
    setError("");
    try {
      if (action === "recall") {
        await invoke("recall_message", { key: person.key, id: items[0].id });
        close();
        return;
      }
      if (action === "export") {
        const from = start ? localDate(start) : 0,
          until = end ? localDate(end, true) : 8640000000000000;
        if (!(until > from)) throw Error("结束日期不能早于开始日期");
        const output = await invoke<{ count: number; path: string } | null>(
          "export_chat",
          {
            options: {
              key: person.key,
              name,
              from,
              until,
              through,
              html,
              offset: -new Date().getTimezoneOffset(),
            },
          },
        );
        if (output)
          setResult("已导出 " + output.count + " 条消息到 " + output.path);
        return;
      }
      if (action === "delete")
        await manage(person.key, { action, ids: items.map((m) => m.id) });
      else await manage(person.key, { action, through });
      close();
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
    }
  }
  return (
    <Dialog
      open
      onOpenChange={(v) => {
        if (!v && !busy) close();
      }}
    >
      <DialogContent className="action-dialog">
        <DialogHeader>
          <DialogTitle>{titles[action]}</DialogTitle>
          <DialogDescription className="wrap-anywhere">
            {action === "recall"
              ? items[0]?.device?.startsWith("nwt:") && !items[0]?.details
                ? "这条单聊消息中的文字和图片将一起撤回。对方已保存的副本仍会保留。"
                : items[0]?.details?.document
                  ? "这段文字和图片属于同一条群图文，将一起撤回。已保存的文件和离线副本仍会保留。"
                  : items[0]?.transfer
                    ? "将停止本次分享并向在线群成员发送撤回请求。对方已保存的文件和离线副本仍会保留。" +
                      (items[0].details?.deliveries.some((d) => d.individual)
                        ? "单聊补发的邀请无法撤回。"
                        : "")
                    : "将向在线设备发送撤回请求。对方可能已保存副本，离线设备和引用摘要不受影响。部分客户端无法确认撤回结果。"
              : action === "clear"
                ? "清空与 " +
                  name +
                  " 的本地消息、收藏、提醒、置顶、文件记录和草稿。此操作无法撤销，磁盘文件和对方记录将保留。"
                : action === "delete"
                  ? "删除所选 " +
                    items.length +
                    " 条本地消息及其收藏、提醒和置顶，保留磁盘文件和对方记录。此操作无法撤销。"
                  : action === "hide"
                    ? "从会话列表移除 " +
                      name +
                      " 并将当前消息标记为已读。历史记录和草稿保留，新消息会让会话重新出现。"
                    : "导出与 " +
                      name +
                      " 的本地消息。日期留空表示不限，附件仅记录名称，请妥善保管明文文件。"}
          </DialogDescription>
        </DialogHeader>
        {result ? (
          <div role="status" className="wrap-anywhere rounded-lg bg-muted p-3">
            {result}
          </div>
        ) : (
          <>
            {action === "delete" && (
              <div className="message-review">
                {items.map((m) => (
                  <p key={m.id}>{describe(m)}</p>
                ))}
              </div>
            )}
            {action === "export" && (
              <>
                <div className="export-range">
                  <label>
                    开始日期
                    <Input
                      type="date"
                      value={start}
                      onChange={(e) => setStart(e.target.value)}
                    />
                  </label>
                  <label>
                    结束日期
                    <Input
                      type="date"
                      value={end}
                      onChange={(e) => setEnd(e.target.value)}
                    />
                  </label>
                </div>
                <div className="flex gap-2">
                  {["TXT 纯文本", "HTML 网页"].map((s, i) => (
                    <Button
                      key={s}
                      variant={html === !!i ? "default" : "outline"}
                      aria-pressed={html === !!i}
                      onClick={() => setHtml(!!i)}
                    >
                      {s}
                    </Button>
                  ))}
                </div>
              </>
            )}
          </>
        )}
        {error && (
          <p role="alert" className="file-error">
            {error}
          </p>
        )}
        <DialogFooter>
          <Button variant="outline" disabled={busy} onClick={close}>
            {result ? "完成" : "取消"}
          </Button>
          {!result && (
            <Button
              disabled={busy}
              variant={dangerous ? "destructive" : "default"}
              onClick={confirm}
            >
              {busy
                ? "处理中…"
                : action === "recall"
                  ? "确认撤回"
                  : action === "export"
                    ? "选择保存位置"
                    : action === "hide"
                      ? "确认移除"
                      : action === "clear"
                        ? "确认清空"
                        : "确认删除"}
            </Button>
          )}
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}
