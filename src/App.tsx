import { Reminders } from "./Reminders";
import { useMcpDrafts } from "./mcpDrafts";
import { Portrait, loadPortrait } from "./OwnCard";
import { lazy, Suspense, useState, useEffect, useRef } from "react";
import {
  Star,
  Search,
  ArrowDownUp,
  ChartNoAxesColumnIncreasing,
  ClipboardCheck,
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
import type { NetworkTab } from "./NetworkPanel";
import { Separator } from "@/components/ui/separator";
import { UsersRound as GroupIcon } from "lucide-react";
import { Contacts } from "./Contacts";
import { ListDivider } from "./PaneControls";
import { Conversation } from "./Conversation";
import { useSession, inProgress } from "./session";
import bubbles from "./bubbles.svg";

const Preferences = lazy(async () => ({
  default: (await import("./Preferences")).Preferences,
}));
const Security = lazy(async () => ({
  default: (await import("./Security")).Security,
}));
const Library = lazy(async () => ({
  default: (await import("./Library")).Library,
}));
const NetworkPanel = lazy(async () => ({
  default: (await import("./NetworkPanel")).NetworkPanel,
}));
const Transfers = lazy(() => import("./TransferCenter"));
const McpPanel = lazy(() => import("./McpPanel"));
const McpApprovals = lazy(() => import("./McpApprovals"));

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
  const { mode, busy, connect, disconnect, refresh, waiting, network } =
    useSession();
  return (
    <Empty className="welcome">
      <img src={bubbles} alt="" />
      <EmptyHeader>
        <EmptyTitle>
          {waiting
            ? "正在等待网络"
            : !mode
              ? "连接到局域网"
              : mode === "local"
                ? "本机测试"
                : "已连接到局域网"}
        </EmptyTitle>
        <EmptyDescription>
          {waiting ||
            (!mode
              ? network?.prefs.broadcast === false
                ? "仅向已保存的地址发送定向发现。"
                : "发现在线联系人，开始内网聊天。"
              : mode === "local"
                ? "选择回声助手，测试文字和文件收发。"
                : "选择在线联系人，开始内网聊天。")}
        </EmptyDescription>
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
      <p>{mode === "local" ? "127.0.0.1" : "UDP 2425"} · IPMsg</p>
    </Empty>
  );
}

export function App() {
  const [modal, setModal] = useState<
    | "settings"
    | "security"
    | "mcp"
    | "approvals"
    | NetworkTab
    | "transfers"
    | "search"
    | "stars"
    | null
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
  const [returnToMcp, setReturnToMcp] = useState(false);
  function review(fromMcp = false) {
    setReturnToMcp(fromMcp);
    setDrawer(false);
    setModal("approvals");
  }
  const inbox = useMcpDrafts(modal === "approvals", () => {
    // A tray click must not discard an open credential, file or editor dialog.
    if (!document.querySelector('[role="dialog"]:not([data-closed])')) review();
  });
  function locate(key: string, id: number) {
    setModal(null);
    setDrawer(false);
    void useSession.getState().locate(key, id);
  }
  const { peers, selected, select, error, tab, unreadJump } = useSession();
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
  const library = modal === "search" || modal === "stars";
  const networkOpen =
    modal === "logs" || modal === "network" || modal === "addresses";
  const contact = peers[selected];
  const tasks = useSession(
    (s) => s.transfers.filter((r) => inProgress(r.item)).length,
  );
  const unread = Object.values(peers).reduce((n, p) => n + p.unread, 0);
  function show(next: "recent" | "contacts" | "rooms") {
    useSession.setState({ tab: next });
    if (window.matchMedia("(max-width: 700px)").matches)
      setDrawer(!drawer || tab !== next);
    else if (tab === next)
      document.querySelector<HTMLInputElement>(".searchbox input")?.focus();
  }
  function choose(key: string) {
    select(key);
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
          {unread > 0 && (
            <span className="nav-count">{unread > 99 ? "99+" : unread}</span>
          )}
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
          {Object.values(peers).some((p) => p.seat?.state === "invited") && (
            <span className="nav-count">!</span>
          )}
        </Button>
        <Button
          variant="ghost"
          size="icon"
          aria-label="全局搜索"
          title="全局搜索 (Ctrl + K)"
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
          aria-label="AI 草稿审批"
          title="AI 草稿审批"
          aria-pressed={modal === "approvals"}
          onClick={() => review()}
        >
          <ClipboardCheck />
          {inbox.count > 0 && (
            <span className="nav-count">
              {inbox.count > 99 ? "99+" : inbox.count}
            </span>
          )}
        </Button>
        <Button
          size="icon"
          variant="ghost"
          aria-label="文件传输"
          title="文件传输"
          aria-pressed={modal === "transfers"}
          onClick={() => showTransfers("")}
        >
          <ArrowDownUp />
          {tasks > 0 && <span className="nav-count">{tasks}</span>}
        </Button>
        <Button
          size="icon"
          variant="ghost"
          aria-label="连接日志"
          title="网络诊断与连接日志"
          aria-pressed={networkOpen}
          onClick={() => setModal("logs")}
        >
          <ChartNoAxesColumnIncreasing />
        </Button>
        <Button
          size="icon"
          variant="ghost"
          aria-label="设置"
          title="设置"
          aria-pressed={modal === "settings"}
          onClick={() => setModal("settings")}
        >
          <Settings />
        </Button>
      </nav>
      {!modal && inbox.toast && (
        <div className="due-toast draft-toast" role="status">
          <button onClick={() => review()}>
            <ClipboardCheck size={16} />
            {inbox.count} 条 AI 草稿待审批 · 查看
          </button>
          <button aria-label="收起审批提示" onClick={inbox.dismiss}>
            <X size={16} />
          </button>
        </div>
      )}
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
          <Conversation
            key={contact.key + ":" + unreadJump}
            contact={contact}
            onBack={() => choose("")}
            onFiles={(recovery) => showTransfers(contact.key, recovery)}
            covered={!!modal || drawer}
          />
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
      >
        <DialogContent
          finalFocus={modal === "transfers" ? fileOpener : undefined}
          className={
            library
              ? "library-dialog"
              : modal === "transfers"
                ? "transfer-dialog"
                : modal === "security"
                  ? "settings-dialog security-dialog"
                  : modal === "mcp"
                    ? "settings-dialog mcp-dialog"
                    : modal === "approvals"
                      ? "approvals-dialog"
                      : modal === "settings"
                        ? "settings-dialog preferences-dialog"
                        : networkOpen
                          ? "network-dialog"
                          : ""
          }
        >
          {library ? (
            <Suspense fallback={<span role="status">正在加载记录…</span>}>
              <Library
                starred={modal === "stars"}
                open={(key, id) => {
                  setModal(null);
                  setDrawer(false);
                  if (id) void useSession.getState().locate(key, id);
                  else choose(key);
                }}
              />
            </Suspense>
          ) : modal === "transfers" ? (
            <Suspense fallback={null}>
              <Transfers thread={fileKey} recovery={recoveryOnly} />
            </Suspense>
          ) : modal === "security" ? (
            <Suspense fallback={<span role="status">正在加载安全设置…</span>}>
              <Security back={() => setModal("settings")} />
            </Suspense>
          ) : modal === "mcp" ? (
            <Suspense fallback={<span role="status">正在加载 MCP 设置…</span>}>
              <McpPanel
                back={() => setModal("settings")}
                locate={locate}
                review={() => review(true)}
                pending={inbox.count}
              />
            </Suspense>
          ) : modal === "approvals" ? (
            <Suspense fallback={<span role="status">正在加载 AI 草稿…</span>}>
              <McpApprovals
                back={returnToMcp ? () => setModal("mcp") : undefined}
                locate={locate}
                inbox={inbox}
              />
            </Suspense>
          ) : modal === "settings" ? (
            <Suspense fallback={<span role="status">正在加载个人设置…</span>}>
              <Preferences
                openMcp={() => setModal("mcp")}
                openSecurity={() => setModal("security")}
                close={() => setModal(null)}
                openNetwork={() => setModal("network")}
              />
            </Suspense>
          ) : modal ? (
            <Suspense fallback={<span role="status">正在加载网络设置…</span>}>
              <NetworkPanel initial={modal} />
            </Suspense>
          ) : null}
        </DialogContent>
      </Dialog>
    </div>
  );
}
