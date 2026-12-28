import { usePersonal } from "@/stores/personal";
import { useRef, useEffect, type ReactNode } from "react";
import { isImage } from "@/components/shared/ImagePreview";
import {
  Pin,
  Bell,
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
  Clock3,
  EyeOff,
  X,
  Shield,
} from "lucide-react";
import { Button } from "@/components/ui/button";
import type { Message } from "@/types/session";
import { inProgress } from "@/stores/session";
import { mod } from "@/lib/platform";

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
  | "mute"
  | "device";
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
        m.document_id?.endsWith(`:${m.transfer.classic_document}`)) ||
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
  outbox,
  at,
  act,
  close,
  muted,
  device,
}: {
  device?: boolean;
  nativeRoom?: boolean;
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
          {outbox && entry("outbox", "待发送消息", <Clock3 />)}
          {entry("mute", muted ? "关闭免打扰" : "消息免打扰", <BellOff />)}
          {device && entry("device", "设备与安全", <Shield />)}
          {entry("export", "导出聊天记录", <FileDown />)}
          {entry("hide", "移除会话", <EyeOff />)}
          <hr />
          {entry("clear", "清空聊天记录", <Trash2 />)}
        </>
      )}
    </div>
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
        Shift 连选 · {mod} + Shift + F 转发 · Esc 退出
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
        title={`转发（${mod} + Shift + F）`}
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
