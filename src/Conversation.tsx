import { Fragment, useEffect, useLayoutEffect, useRef, useState } from "react";
import {
  ArrowLeft,
  FolderClosed,
  CheckCheck,
  Clock,
  CircleAlert,
  Search,
  Send,
  X,
  ArrowDown,
} from "lucide-react";
import { Button } from "@/components/ui/button";
import { Empty } from "@/components/ui/empty";
import {
  Dialog,
  DialogContent,
  DialogHeader,
  DialogTitle,
  DialogDescription,
  DialogFooter,
} from "@/components/ui/dialog";
import { Textarea } from "@/components/ui/textarea";
import { Input } from "@/components/ui/input";
import {
  useSession,
  charset,
  displayName,
  type Contact,
  type Message,
} from "./session";
import { ContactEditor } from "./ContactEditor";

import { Composer } from "./Attachments";
import { FileCard } from "./Transfers";

const status = { pending: "待确认", delivered: "已送达", timeout: "未确认" };
const clock = new Intl.DateTimeFormat("zh-CN", {
  hour: "2-digit",
  minute: "2-digit",
  hour12: false,
});
function dateLabel(at: number) {
  const d = new Date(at);
  return d.toDateString() === new Date().toDateString()
    ? "今天"
    : d.toLocaleDateString("zh-CN");
}

function MessageRow({
  thread,
  m,
  query,
  retry,
}: {
  thread: string;
  m: Message;
  query: string;
  retry?: (m: Message) => void;
}) {
  const latest = useSession((s) =>
    m.transfer
      ? s.transfers.find((r) => r.item.uid === m.transfer?.uid)?.item
      : null,
  );
  const index = query ? m.text.toLowerCase().indexOf(query.toLowerCase()) : -1;
  const Status =
    m.status === "timeout"
      ? CircleAlert
      : m.status === "pending"
        ? Clock
        : CheckCheck;
  return (
    <div className="line" data-mine={m.status !== null}>
      {m.transfer ? (
        <FileCard thread={thread} item={latest ?? m.transfer} />
      ) : (
        <div className="bubble">
          {index < 0 ? (
            m.text
          ) : (
            <>
              {m.text.slice(0, index)}
              <mark>{m.text.slice(index, index + query.length)}</mark>
              {m.text.slice(index + query.length)}
            </>
          )}
        </div>
      )}
      <small
        data-status={m.transfer ? null : m.status}
        title={new Date(m.at).toLocaleString()}
      >
        {clock.format(m.at)}
        {m.status && !m.transfer && (
          <>
            <Status />
            {status[m.status]}
            {m.status === "timeout" && (
              <button
                className="retry-message"
                disabled={!retry}
                title={retry ? "重新发送这条消息" : "对方在线后可重发"}
                onClick={() => retry?.(m)}
              >
                重发
              </button>
            )}
          </>
        )}
      </small>
    </div>
  );
}

export function Conversation({
  contact: p,
  onBack,
  onFiles,
  covered,
}: {
  contact: Contact;
  onBack: () => void;
  onFiles: () => void;
  covered: boolean;
}) {
  const [text, setText] = useState("");
  const [sending, setSending] = useState(false);
  const [retry, setRetry] = useState<Message | null>(null);
  const [searching, setSearching] = useState(false);
  const [filter, setFilter] = useState("");
  const [atBottom, setBottom] = useState(true);
  const viewport = useRef<HTMLDivElement>(null);
  const oldHeight = useRef<number | null>(null);
  const { send, page, loading, load, query, read, mode, busy, connect } =
    useSession();
  const last = page.messages.at(-1)?.id;
  const lastStage = page.messages.at(-1)?.transfer?.stage;
  const canSend = !!text.trim() && p.online && !sending && !busy;
  const canRetry = !!mode && p.online && !sending && !busy;
  async function resend() {
    if (!canRetry || !retry || retry.transfer || retry.status !== "timeout")
      return;
    setSending(true);
    // Keep the original receipt and the editor draft. The new packet has its own ID.
    if (await send(p.key, retry.text)) {
      if (searching) closeSearch();
      jump();
    }
    setRetry(null);
    setSending(false);
  }
  async function submit() {
    if (!canSend) return;
    setSending(true);
    if (await send(p.key, text)) {
      setText("");
      jump();
    }
    setSending(false);
  }
  function jump() {
    const el = viewport.current;
    if (el) el.scrollTop = el.scrollHeight;
    setBottom(true);
  }
  function closeSearch() {
    setFilter("");
    setSearching(false);
    if (query) void load("");
  }
  useEffect(() => {
    if (!searching || filter.trim() === query) return;
    const timer = setTimeout(() => {
      oldHeight.current = null;
      setBottom(true);
      void load(filter.trim());
    }, 200);
    return () => clearTimeout(timer);
  }, [filter, load, query, searching]);
  useLayoutEffect(() => {
    if (loading) return;
    const el = viewport.current;
    if (!el) return;
    if (oldHeight.current !== null) {
      el.scrollTop += el.scrollHeight - oldHeight.current;
      oldHeight.current = null;
    } else if (atBottom) {
      el.scrollTop = el.scrollHeight;
    }
  }, [last, lastStage, loading, atBottom]);
  useEffect(() => {
    if (
      !last ||
      !p.unread ||
      covered ||
      loading ||
      searching ||
      !atBottom ||
      last !== p.last?.id
    )
      return;
    function mark() {
      if (
        last &&
        !document.hidden &&
        document.hasFocus() &&
        !document.querySelector('[role="dialog"]')
      )
        void read(p.key, last);
    }
    mark();
    window.addEventListener("focus", mark);
    document.addEventListener("visibilitychange", mark);
    // Attachment confirmation and image previews mount portals on the body.
    const dialogs = new MutationObserver(mark);
    dialogs.observe(document.body, { childList: true });
    return () => {
      dialogs.disconnect();
      window.removeEventListener("focus", mark);
      document.removeEventListener("visibilitychange", mark);
    };
  }, [
    read,
    last,
    p.key,
    p.unread,
    p.last?.id,
    covered,
    searching,
    atBottom,
    loading,
  ]);
  return (
    <article className="conversation">
      <header>
        <Button
          variant="ghost"
          size="icon"
          aria-label="返回主页"
          title="返回主页"
          onClick={onBack}
        >
          <ArrowLeft />
        </Button>
        <div className="min-w-0 flex-1">
          <h2 className="truncate" title={p.nick}>
            {displayName(p)}
          </h2>
          <p className="truncate">
            <i data-active={p.online} />
            {p.online ? p.client : "离线"} ·{" "}
            {p.key === "local:echo" ? "本机测试" : p.addr} · {charset(p)} · 明文
          </p>
        </div>
        <ContactEditor person={p} />
        <Button
          variant="ghost"
          size="icon"
          title="聊天文件"
          aria-label="聊天文件"
          onClick={onFiles}
        >
          <FolderClosed />
        </Button>
        <Button
          size="icon"
          variant="ghost"
          aria-label={searching ? "关闭搜索" : "搜索聊天记录"}
          title={searching ? "关闭搜索" : "搜索聊天记录"}
          onClick={() => (searching ? closeSearch() : setSearching(true))}
        >
          {searching ? <X /> : <Search />}
        </Button>
      </header>
      {searching && (
        <div className="history-search">
          <Input
            autoFocus
            type="search"
            aria-label="查找当前会话"
            placeholder="查找当前会话中的消息"
            value={filter}
            onChange={(e) => setFilter(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === "Escape") closeSearch();
            }}
          />
          <small aria-live="polite">
            {loading
              ? "查找中…"
              : query
                ? page.messages.length + (page.more ? "+" : "") + " 条"
                : "全部记录"}
          </small>
        </div>
      )}
      <div
        className="messages"
        role="log"
        ref={viewport}
        onScroll={(e) => {
          const el = e.currentTarget;
          setBottom(el.scrollHeight - el.scrollTop - el.clientHeight < 36);
        }}
      >
        {page.more && (
          <Button
            variant="ghost"
            size="sm"
            className="self-center"
            disabled={loading}
            onClick={() => {
              oldHeight.current = viewport.current?.scrollHeight ?? null;
              void load(query, true);
            }}
          >
            {loading ? "加载中…" : "加载更早消息"}
          </Button>
        )}
        {!page.messages.length && (
          <Empty>
            {loading
              ? "正在读取记录…"
              : query
                ? "没有匹配的聊天记录"
                : "发送第一条消息"}
          </Empty>
        )}
        {page.messages.map((m, i) => (
          <Fragment key={m.id}>
            {(!i || dateLabel(m.at) !== dateLabel(page.messages[i - 1].at)) && (
              <time className="date-line">{dateLabel(m.at)}</time>
            )}
            <MessageRow
              thread={p.key}
              m={m}
              query={query}
              retry={canRetry ? setRetry : undefined}
            />
          </Fragment>
        ))}
      </div>
      <Dialog
        open={!!retry}
        onOpenChange={(v) => {
          if (!v && !sending) setRetry(null);
        }}
      >
        {retry && (
          <DialogContent className="grid-cols-[minmax(0,1fr)]">
            <DialogHeader>
              <DialogTitle>重新发送消息</DialogTitle>
              <DialogDescription className="wrap-anywhere">
                {p.online
                  ? displayName(p) + " 可能已经收到原消息。确认后会再发送一次。"
                  : "联系人已离线，暂时无法重发。"}
              </DialogDescription>
            </DialogHeader>
            <blockquote className="max-h-[30dvh] overflow-auto rounded-lg bg-muted p-3 whitespace-pre-wrap wrap-anywhere">
              {retry.text}
            </blockquote>
            <DialogFooter>
              <Button
                variant="outline"
                disabled={sending}
                onClick={() => setRetry(null)}
              >
                取消
              </Button>
              <Button disabled={!canRetry} onClick={resend}>
                确认重发
              </Button>
            </DialogFooter>
          </DialogContent>
        )}
      </Dialog>
      {!atBottom && !searching && (
        <Button className="jump" variant="outline" size="sm" onClick={jump}>
          <ArrowDown data-icon="inline-start" />
          {p.unread ? p.unread + " 条未读" : "回到最新"}
        </Button>
      )}
      {!searching &&
        (p.online ? (
          <Composer
            contact={p}
            jump={jump}
            sendButton={
              <Button disabled={!canSend} onClick={submit}>
                <Send data-icon="inline-start" />
                发送
              </Button>
            }
          >
            <Textarea
              placeholder="输入消息…"
              aria-label="输入消息"
              value={text}
              readOnly={sending}
              onChange={(e) => setText(e.target.value)}
              onKeyDown={(e) => {
                if (
                  e.key === "Enter" &&
                  !e.shiftKey &&
                  !e.nativeEvent.isComposing &&
                  e.keyCode !== 229
                ) {
                  e.preventDefault();
                  void submit();
                }
              }}
            />
          </Composer>
        ) : (
          <div className="offline-panel">
            <small>{mode ? "联系人已离线" : "正在查看本地聊天记录"}</small>
            {!mode && (
              <Button
                variant="outline"
                size="sm"
                disabled={busy}
                onClick={() =>
                  connect(p.key === "local:echo" ? "local" : "lan")
                }
              >
                {p.key === "local:echo" ? "本机测试" : "开始发现"}
              </Button>
            )}
          </div>
        ))}
    </article>
  );
}
