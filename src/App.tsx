import { useState } from "react";
import {
  Activity,
  ArrowDownUp,
  MessageCircleMore,
  MessagesSquare,
  Radio,
  Settings,
  Terminal,
  Users,
  Unplug,
  X,
} from "lucide-react";
import { Button } from "@/components/ui/button";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import {
  Empty,
  EmptyHeader,
  EmptyTitle,
  EmptyDescription,
  EmptyContent,
} from "@/components/ui/empty";
import { Field, FieldGroup, FieldLabel } from "@/components/ui/field";
import { Input } from "@/components/ui/input";
import { Separator } from "@/components/ui/separator";
import { Contacts } from "./Contacts";
import { Conversation } from "./Conversation";
import { Transfers } from "./Transfers";
import { useSession, inProgress } from "./session";
import bubbles from "./bubbles.svg";

function Welcome() {
  const { mode, busy, connect, disconnect, refresh } = useSession();
  return (
    <Empty className="welcome">
      <img src={bubbles} alt="" />
      <EmptyHeader>
        <EmptyTitle>
          {!mode
            ? "连接到局域网"
            : mode === "local"
              ? "本机测试"
              : "已连接到局域网"}
        </EmptyTitle>
        <EmptyDescription>
          {!mode
            ? "发现在线联系人，开始内网聊天。"
            : mode === "local"
              ? "选择回声助手，测试文字和文件收发。"
              : "选择在线联系人，开始内网聊天。"}
        </EmptyDescription>
      </EmptyHeader>
      <EmptyContent>
        <Button
          disabled={busy}
          onClick={() => (mode ? refresh() : connect("lan"))}
        >
          <Radio data-icon="inline-start" />
          {mode ? "刷新联系人" : "开始发现"}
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

function Preferences({ close }: { close: () => void }) {
  const { nick, mode, bound, busy, save, disconnect } = useSession();
  const [name, setName] = useState(nick);
  return (
    <>
      <DialogHeader>
        <DialogTitle>连接设置</DialogTitle>
        <DialogDescription>
          {mode
            ? "断开后可修改昵称，聊天记录会保留在本机。"
            : "消息以明文传输并保存在本机，请仅在可信局域网使用。"}
        </DialogDescription>
      </DialogHeader>
      <form
        onSubmit={(e) => {
          e.preventDefault();
          if (!mode && name.trim()) {
            save(name.trim());
            close();
          }
        }}
      >
        <FieldGroup>
          <Field>
            <FieldLabel htmlFor="nick">显示昵称</FieldLabel>
            <Input
              id="nick"
              required
              maxLength={24}
              value={name}
              disabled={!!mode}
              onChange={(e) => setName(e.target.value)}
            />
          </Field>
          {mode ? (
            <>
              <p>UDP · {bound}</p>
              <Button
                type="button"
                variant="outline"
                disabled={busy}
                onClick={async () => {
                  await disconnect();
                  close();
                }}
              >
                断开连接
              </Button>
            </>
          ) : (
            <Button type="submit" disabled={!name.trim()}>
              保存
            </Button>
          )}
        </FieldGroup>
      </form>
    </>
  );
}

export function App() {
  const [modal, setModal] = useState<"settings" | "logs" | "transfers" | null>(
    null,
  );
  const [drawer, setDrawer] = useState(false);
  const { peers, selected, log, select, error, tab, unreadJump } = useSession();
  const contact = peers[selected];
  const tasks = useSession(
    (s) => s.transfers.filter((r) => inProgress(r.item)).length,
  );
  const unread = Object.values(peers).reduce((n, p) => n + p.unread, 0);
  function show(next: "recent" | "contacts") {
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
        <MessageCircleMore className="brand-icon" aria-hidden />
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
          <Users />
        </Button>
        <Button
          size="icon"
          variant="ghost"
          aria-label="文件传输"
          title="文件传输"
          aria-pressed={modal === "transfers"}
          onClick={() => setModal("transfers")}
        >
          <ArrowDownUp />
          {tasks > 0 && <span className="nav-count">{tasks}</span>}
        </Button>
        <Button
          size="icon"
          variant="ghost"
          aria-label="连接日志"
          title="连接日志"
          aria-pressed={modal === "logs"}
          onClick={() => setModal("logs")}
        >
          <Activity />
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
      {drawer && (
        <button
          className="backdrop"
          aria-label="收起联系人"
          onClick={() => setDrawer(false)}
        />
      )}
      <Contacts
        key={tab + unreadJump}
        open={drawer}
        onSelect={choose}
        onSettings={() => setModal("settings")}
      />
      <main>
        {contact ? (
          <Conversation
            key={contact.key + ":" + unreadJump}
            contact={contact}
            onBack={() => choose("")}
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
          className={modal === "transfers" ? "transfer-dialog" : ""}
        >
          {modal === "transfers" ? (
            <Transfers />
          ) : modal === "settings" ? (
            <Preferences close={() => setModal(null)} />
          ) : (
            <>
              <DialogHeader>
                <DialogTitle>连接日志</DialogTitle>
                <DialogDescription>
                  最近 100 条网络事件，不记录消息正文。
                </DialogDescription>
              </DialogHeader>
              <div className="log">
                {log.length ? (
                  log.map((l, i) => <p key={i}>{l}</p>)
                ) : (
                  <Empty>暂无网络事件</Empty>
                )}
              </div>
            </>
          )}
        </DialogContent>
      </Dialog>
    </div>
  );
}
