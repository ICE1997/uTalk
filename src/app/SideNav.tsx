import { Reminders } from "@/features/history/Reminders";
import { Star, ArrowDownUp, Settings } from "lucide-react";
import { Button } from "@/components/ui/button";
import { useSession } from "@/stores/session";
import { transferStatus } from "@/lib/transferStatus";
import { useTransferTime } from "@/hooks/useTransferTime";
import { selectInvited, selectUnread } from "./navigation";

// Keep background activity out of the component that owns the active chat.
export function UnreadBadge() {
  const count = useSession(selectUnread);
  return (
    count > 0 && <span className="nav-count">{count > 99 ? "99+" : count}</span>
  );
}

export function InviteBadge() {
  const invited = useSession(selectInvited);
  return invited ? <span className="nav-count">!</span> : null;
}

export function TransferBadge() {
  // 只计最近传输中的进行中卡片。待发草稿、待接收和异常任务由会话提示。
  const now = useTransferTime("live");
  const count = useSession((s) =>
    s.transfers.reduce(
      (n, r) => n + Number(transferStatus(r, now) === "active"),
      0,
    ),
  );
  return count > 0 && <span className="nav-count">{count}</span>;
}

export type ListTab = "recent" | "contacts" | "rooms";

/** The list's tab strip, with unread and invitation counts. */
export function SideTabs({
  tab,
  show,
}: {
  tab: string;
  show: (tab: ListTab) => void;
}) {
  return (
    <nav aria-label="主菜单" className="side-tabs">
      <button
        aria-label="会话"
        aria-pressed={tab === "recent"}
        onClick={() => show("recent")}
      >
        会话
        <UnreadBadge />
      </button>
      <button
        aria-label="联系人"
        aria-pressed={tab === "contacts"}
        onClick={() => show("contacts")}
      >
        联系人
      </button>
      <button
        aria-label="群聊"
        aria-pressed={tab === "rooms"}
        title="群聊与群发"
        onClick={() => show("rooms")}
      >
        群聊
        <InviteBadge />
      </button>
    </nav>
  );
}

/** Tools under the list: stars, reminders, transfers and settings. */
export function SideTools({
  modal,
  settings,
  open,
  showTransfers,
  onJump,
}: {
  modal: string | null;
  settings: boolean;
  open: (modal: "stars" | "settings") => void;
  showTransfers: () => void;
  onJump: () => void;
}) {
  return (
    <div className="side-tools" role="toolbar" aria-label="工具">
      <Button
        variant="ghost"
        size="icon"
        aria-label="收藏夹"
        title="收藏夹"
        aria-pressed={modal === "stars"}
        onClick={() => open("stars")}
      >
        <Star />
      </Button>
      <Reminders onJump={onJump} />
      <Button
        size="icon"
        variant="ghost"
        aria-label="文件传输"
        title="文件传输"
        aria-pressed={modal === "transfers"}
        onClick={showTransfers}
      >
        <ArrowDownUp />
        <TransferBadge />
      </Button>
      <Button
        size="icon"
        variant="ghost"
        aria-label="设置"
        title="设置"
        aria-pressed={settings}
        onClick={() => open("settings")}
      >
        <Settings />
      </Button>
    </div>
  );
}
