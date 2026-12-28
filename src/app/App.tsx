import { Titlebar } from "./Titlebar";
import { preloadable, preloadSplitModules } from "@/lib/preload";
import { composeIntent, requestComposeFocus } from "@/lib/composeIntent";
import { isMac } from "@/lib/platform";
import { isTauri } from "@tauri-apps/api/core";
import { Reminders } from "@/features/history/Reminders";
import { Portrait, loadPortrait } from "@/features/settings/OwnCard";
import { Suspense, useState, useEffect, useRef } from "react";
import {
  Star,
  ArrowDownUp,
  Radio,
  Settings,
  Terminal,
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
import { Contacts } from "@/features/contacts/Contacts";
import { ListDivider } from "@/components/shared/PaneControls";
import { useSession } from "@/stores/session";
import { transferStatus } from "@/features/transfers/transferStatus";
import { useTransferTime } from "@/features/transfers/useTransferTime";
import { selectInvited, selectUnread } from "./navigation";
import bubbles from "@/bubbles.svg";

const ContactPage = preloadable(
  async () => (await import("@/features/contacts/ContactEditor")).ContactPage,
);
const Conversation = preloadable(
  async () => (await import("@/features/chat/Conversation")).Conversation,
);
const Preferences = preloadable(
  async () => (await import("@/features/settings/Preferences")).Preferences,
);
const Library = preloadable(
  async () => (await import("@/features/history/Library")).Library,
);
const Transfers = preloadable(
  async () => (await import("@/features/transfers/TransferCenter")).default,
);

function SelfCard({ open }: { open: () => void }) {
  useEffect(loadPortrait, []);
  const mode = useSession((s) => s.mode);
  const waiting = useSession((s) => s.waiting);
  const name = useSession((s) => s.customNick ?? s.deviceNick);
  const online = !!mode && !waiting;
  return (
    <button
      type="button"
      className="self-card profile"
      onClick={open}
      title={name + " · 个人设置"}
      aria-label="个人设置"
    >
      <span className="self-avatar">
        <Portrait />
        <i data-active={online} />
      </span>
      <span className="identity">
        <strong>{name}</strong>
        <small>
          {waiting
            ? "等待重连"
            : mode === "local"
              ? "本机测试"
              : mode === "lan"
                ? "在线 · 局域网已连接"
                : "未连接"}
        </small>
      </span>
    </button>
  );
}

function Welcome({ settings }: { settings: () => void }) {
  const mode = useSession((s) => s.mode);
  const waiting = useSession((s) => s.waiting);
  const busy = useSession((s) => s.busy);
  const targeted = useSession((s) => s.network?.prefs.broadcast === false);
  const note = waiting || (!mode && targeted ? "仅向定向地址发送上线通知" : "");
  const { connect, disconnect, refresh } = useSession.getState();
  return (
    <Empty className="welcome">
      {/* Narrow windows hide the sidebar here, so settings stay reachable. */}
      <Button
        variant="ghost"
        size="icon"
        className="welcome-settings"
        aria-label="设置"
        title="设置"
        onClick={settings}
      >
        <Settings />
      </Button>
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

// Windows draws its own title bar; macOS keeps the system traffic lights.
const frameless = !isMac && isTauri();
if (frameless) document.documentElement.dataset.titlebar = "";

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
    setProfile("");
    void useSession.getState().locate(key, id);
  }
  const contact = useSession((s) => s.peers[s.selected]);
  const tab = useSession((s) => s.tab);
  const unreadJump = useSession((s) => s.unreadJump);
  const error = useSession((s) => s.error);
  // Fetch dialogs and pages after the first screen, so first opens are instant.
  useEffect(preloadSplitModules, []);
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
    if (next !== "contacts") setProfile("");
    if (window.matchMedia("(max-width: 700px)").matches)
      setDrawer(!drawer || tab !== next);
    else if (tab === next)
      document.querySelector<HTMLInputElement>(".searchbox input")?.focus();
  }
  // The contact whose page fills the main area (contacts tab).
  const [profile, setProfile] = useState("");
  function choose(key: string) {
    setProfile("");
    useSession.getState().select(key);
    setDrawer(false);
  }
  function showProfile(key: string) {
    useSession.getState().select(key);
    setProfile(key);
    setDrawer(false);
  }
  const linked = useSession((s) => !!s.mode && !s.waiting);
  return (
    <>
      {frameless && <Titlebar />}
      <div
        className="layout"
        // Narrow windows show one pane: the chat, the connection state while
        // offline, otherwise the list.
        data-view={contact ? "chat" : linked ? "list" : "home"}
      >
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
            onProfile={showProfile}
            onAdd={() => setModal("addresses")}
            onSearch={() => setModal("search")}
            profile={<SelfCard open={() => setModal("settings")} />}
            tabs={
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
            }
            tools={
              <div className="side-tools" role="toolbar" aria-label="工具">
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
              </div>
            }
          />
          <ListDivider />
        </div>
        <main>
          {contact && profile === contact.key ? (
            <Suspense fallback={null}>
              <ContactPage
                person={contact}
                message={() => {
                  requestComposeFocus();
                  setProfile("");
                }}
                sendFile={() => {
                  composeIntent.file = true;
                  setProfile("");
                }}
              />
            </Suspense>
          ) : contact ? (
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
              <Welcome settings={() => setModal("settings")} />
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
            // The search palette closes with Esc; the others carry ×.
            showCloseButton={view !== "search" && !settings}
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
                <Preferences
                  addContact={view === "addresses"}
                  locate={locate}
                />
              </Suspense>
            ) : null}
          </DialogContent>
        </Dialog>
      </div>
    </>
  );
}
