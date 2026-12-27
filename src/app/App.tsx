import { Reminders } from "@/features/history/Reminders";
import { Portrait, loadPortrait } from "@/features/settings/OwnCard";
import { lazy, Suspense, useState, useEffect, useRef } from "react";
import {
  Star,
  Search,
  ArrowDownUp,
  MessagesSquare,
  Radio,
  Settings,
  Terminal,
  BookUser,
  Unplug,
  X,
} from "lucide-react";
import { Button } from "@/components/ui/button";
import { Dialog, DialogContent } from "@/components/ui/dialog";
import {
  Empty,
  EmptyHeader,
  EmptyTitle,
  EmptyDescription,
  EmptyContent,
} from "@/components/ui/empty";
import { Separator } from "@/components/ui/separator";
import { UsersRound as GroupIcon } from "lucide-react";
import { Contacts } from "@/features/contacts/Contacts";
import { ListDivider } from "@/components/shared/PaneControls";
import { useSession } from "@/stores/session";
import { transferStatus } from "@/features/transfers/transferStatus";
import { useTransferTime } from "@/features/transfers/useTransferTime";
import { selectInvited, selectUnread } from "./navigation";
import bubbles from "@/bubbles.svg";
import { mod } from "@/lib/platform";

const Conversation = lazy(async () => ({
  default: (await import("@/features/chat/Conversation")).Conversation,
}));
const Preferences = lazy(async () => ({
  default: (await import("@/features/settings/Preferences")).Preferences,
}));
const Library = lazy(async () => ({
  default: (await import("@/features/history/Library")).Library,
}));
const Transfers = lazy(() => import("@/features/transfers/TransferCenter"));

function SelfButton({ open }: { open: () => void }) {
  useEffect(loadPortrait, []);
  const online = useSession((s) => !!s.mode && !s.waiting);
  const name = useSession((s) => s.customNick ?? s.deviceNick);
  return (
    <button
      type="button"
      className="self-avatar"
      onClick={open}
      title={name + " · 个人设置"}
      aria-label="个人设置"
    >
      <Portrait />
      <i data-active={online} />
    </button>
  );
}

function Welcome() {
  const mode = useSession((s) => s.mode);
  const waiting = useSession((s) => s.waiting);
  const busy = useSession((s) => s.busy);
  const targeted = useSession((s) => s.network?.prefs.broadcast === false);
  const note = waiting || (!mode && targeted ? "仅向定向地址发送上线通知" : "");
  const { connect, disconnect, refresh } = useSession.getState();
  return (
    <Empty className="welcome">
      <img src={bubbles} alt="" />
      <EmptyHeader>
        <EmptyTitle role="status">
          {waiting
            ? "等待重连"
            : !mode
              ? "连接局域网"
              : mode === "local"
                ? "本机测试中"
                : "局域网已连接"}
        </EmptyTitle>
        {note && <EmptyDescription>{note}</EmptyDescription>}
      </EmptyHeader>
      <EmptyContent>
        <Button
          disabled={busy}
          onClick={() => (mode ? refresh() : connect("lan"))}
        >
          <Radio data-icon="inline-start" />
          {waiting ? "立即重试" : mode ? "刷新联系人" : "开始发现"}
        </Button>
        {mode ? (
          <Button disabled={busy} variant="outline" onClick={disconnect}>
            <Unplug data-icon="inline-start" />
            断开连接
          </Button>
        ) : (
          <Button
            disabled={busy}
            variant="outline"
            onClick={() => connect("local")}
          >
            <Terminal data-icon="inline-start" />
            本机测试
          </Button>
        )}
      </EmptyContent>
    </Empty>
  );
}

// Keep background activity out of the component that owns the active chat.
function UnreadBadge() {
  const count = useSession(selectUnread);
  return (
    count > 0 && <span className="nav-count">{count > 99 ? "99+" : count}</span>
  );
}

function InviteBadge() {
  const invited = useSession(selectInvited);
  return invited ? <span className="nav-count">!</span> : null;
}

function TransferBadge() {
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

export function App() {
  const [modal, setModal] = useState<
    "settings" | "addresses" | "transfers" | "search" | "stars" | null
  >(null);
  const fileOpener = useRef<HTMLElement | null>(null);
  const [recoveryOnly, setRecoveryOnly] = useState(false);
  function showTransfers(key: string, recovery = false) {
    const focused = document.activeElement;
    fileOpener.current =
      focused instanceof HTMLElement && focused !== document.body
        ? focused
        : null;
    fileOpener.current?.blur();
    setFileKey(key);
    setRecoveryOnly(recovery);
    setModal("transfers");
  }
  const [fileKey, setFileKey] = useState("");
  const [drawer, setDrawer] = useState(false);
  function locate(key: string, id: number) {
    setModal(null);
    setDrawer(false);
    void useSession.getState().locate(key, id);
  }
  const contact = useSession((s) => s.peers[s.selected]);
  const tab = useSession((s) => s.tab);
  const unreadJump = useSession((s) => s.unreadJump);
  const error = useSession((s) => s.error);
  // Discover on launch; the connect page is only for after a disconnect or a
  // failure.
  useEffect(() => {
    if (localStorage.getItem("utalk.autoConnect") !== "off")
      void useSession.getState().connect("lan");
  }, []);
  useEffect(() => {
    const shortcut = (e: KeyboardEvent) => {
      if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "k") {
        e.preventDefault();
        if (!document.querySelector('[role="dialog"]:not([data-closed])'))
          setModal("search");
      }
    };
    window.addEventListener("keydown", shortcut);
    return () => window.removeEventListener("keydown", shortcut);
  }, []);
  // Keep rendering the last page while the dialog plays its close
  // animation; clearing it at once collapses the popup to an empty box.
  const [shown, setShown] = useState(modal);
  if (modal && modal !== shown) setShown(modal);
  const view = modal ?? shown;
  const library = view === "search" || view === "stars";
  const settings = view === "settings" || view === "addresses";
  function show(next: "recent" | "contacts" | "rooms") {
    useSession.setState({ tab: next });
    if (window.matchMedia("(max-width: 700px)").matches)
      setDrawer(!drawer || tab !== next);
    else if (tab === next)
      document.querySelector<HTMLInputElement>(".searchbox input")?.focus();
  }
  function choose(key: string) {
    useSession.getState().select(key);
    setDrawer(false);
  }
  return (
    <div className="layout">
      <nav aria-label="主菜单">
        <SelfButton open={() => setModal("settings")} />
        <Separator />

        <Button
          size="icon"
          variant="ghost"
          aria-label="会话"
          title="会话"
          aria-pressed={tab === "recent" && !modal}
          onClick={() => show("recent")}
        >
          <MessagesSquare />
          <UnreadBadge />
        </Button>
        <Button
          size="icon"
          variant="ghost"
          aria-label="联系人"
          title="联系人"
          aria-pressed={tab === "contacts" && !modal}
          onClick={() => show("contacts")}
        >
          <BookUser />
        </Button>
        <Button
          size="icon"
          variant="ghost"
          aria-label="群聊"
          title="群聊与群发"
          aria-pressed={tab === "rooms" && !modal}
          onClick={() => show("rooms")}
        >
          <GroupIcon />
          <InviteBadge />
        </Button>
        <Button
          variant="ghost"
          size="icon"
          aria-label="全局搜索"
          title={`全局搜索 (${mod} + K)`}
          aria-pressed={modal === "search"}
          onClick={() => setModal("search")}
        >
          <Search />
        </Button>
        <Button
          variant="ghost"
          size="icon"
          aria-label="收藏夹"
          title="收藏夹"
          aria-pressed={modal === "stars"}
          onClick={() => setModal("stars")}
        >
          <Star />
        </Button>
        <Reminders onJump={() => setDrawer(false)} />
        <Button
          size="icon"
          variant="ghost"
          aria-label="文件传输"
          title="文件传输"
          aria-pressed={modal === "transfers"}
          onClick={() => showTransfers("")}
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
          onClick={() => setModal("settings")}
        >
          <Settings />
        </Button>
      </nav>
      {drawer && (
        <button
          className="backdrop"
          aria-label="收起联系人"
          onClick={() => setDrawer(false)}
        />
      )}
      <div className="list-pane">
        <Contacts
          key={tab + unreadJump}
          open={drawer}
          onSelect={choose}
          onSettings={() => setModal("settings")}
          onAdd={() => setModal("addresses")}
        />
        <ListDivider />
      </div>
      <main>
        {contact ? (
          <Suspense
            fallback={
              <span
                role="status"
                className="m-auto text-sm text-muted-foreground"
              >
                正在打开会话…
              </span>
            }
          >
            <Conversation
              key={contact.key + ":" + unreadJump}
              contact={contact}
              onBack={() => choose("")}
              onFiles={(recovery) => showTransfers(contact.key, recovery)}
              covered={!!modal || drawer}
            />
          </Suspense>
        ) : (
          <>
            <h1>uTalk</h1>
            <Welcome />
          </>
        )}
        {error && (
          <div role="alert">
            {error}
            <Button
              size="icon-sm"
              variant="ghost"
              aria-label="关闭提示"
              onClick={() => useSession.setState({ error: "" })}
            >
              <X />
            </Button>
          </div>
        )}
      </main>
      <Dialog
        open={!!modal}
        onOpenChange={(v) => {
          if (!v) setModal(null);
        }}
        onOpenChangeComplete={(v) => {
          if (!v) setShown(null);
        }}
      >
        <DialogContent
          finalFocus={view === "transfers" ? fileOpener : undefined}
          className={
            library
              ? "library-dialog"
              : view === "transfers"
                ? "transfer-dialog"
                : settings
                  ? "settings-dialog preferences-dialog"
                  : ""
          }
        >
          {library ? (
            <Suspense fallback={<span role="status">正在加载记录…</span>}>
              <Library
                starred={view === "stars"}
                open={(key, id) => {
                  setModal(null);
                  setDrawer(false);
                  if (id) void useSession.getState().locate(key, id);
                  else choose(key);
                }}
              />
            </Suspense>
          ) : view === "transfers" ? (
            <Suspense fallback={null}>
              <Transfers thread={fileKey} recovery={recoveryOnly} />
            </Suspense>
          ) : settings ? (
            <Suspense fallback={<span role="status">正在加载设置…</span>}>
              <Preferences addContact={view === "addresses"} locate={locate} />
            </Suspense>
          ) : null}
        </DialogContent>
      </Dialog>
    </div>
  );
}
