import { TranscriptCard } from "./TranscriptCard";
import { HistoryDate } from "./HistoryDate";
import { parseTranscript } from "./transcript";
import { Pinned, Schedule } from "./Reminders";
import { usePersonal, mark } from "./personal";
import { Portrait } from "./OwnCard";
import { GroupRoster } from "./GroupRoster";
import { avatarTone } from "./appearance";
import { RecoveryHint, ContactHint, useQueuedItems } from "./TransferActivity";
import { QueuedMessage } from "./QueuedTexts";
import { MoveHint } from "./Relocation";
import { windowHistory } from "./HistoryWindow";
import { department } from "./contactDirectory";
import { DeviceBadge } from "./DeviceBadge";
import {
  PanelRight,
  ChevronUp,
  ChevronDown,
  UsersRound,
  Pin,
} from "lucide-react";
import { DeliveryInfo, RoomPanel } from "./RoomActions";
import {
  joined,
  states,
  localRoom,
  groupType,
  groupStatus,
  waitingForOwner,
} from "./rooms";
import { favoriteImage } from "./stickers";
import { useDrafts } from "./drafts";
import {
  Popup,
  mayRecall,
  ImagePolicy,
  ConfirmAction,
  SelectionBar,
  type MenuAt,
  type Act,
  type Prompt,
} from "./ChatActions";
import { invoke } from "@tauri-apps/api/core";
import {
  memo,
  lazy,
  Suspense,
  useCallback,
  useMemo,
  Fragment,
  useEffect,
  useLayoutEffect,
  useRef,
  useState,
} from "react";
import {
  Monitor,
  Copy,
  Undo2,
  Forward,
  ArrowLeft,
  Reply,
  Ellipsis,
  Star,
  BellOff,
  FolderClosed,
  CheckCheck,
  Clock,
  CircleAlert,
  Search,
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
import { ImagePreview, isImage } from "./ImagePreview";
import { Input } from "@/components/ui/input";
import {
  useSession,
  charset,
  displayEndpoint,
  discoveryLabel,
  directDocument,
  canText,
  canFiles,
  peerInfo,
  displayName,
  type Contact,
  type Message,
} from "./session";
import { ContactEditor } from "./ContactEditor";

const Composer = lazy(() => import("./Attachments"));
import { FileCard } from "./Transfers";

function ReplyImage({ uid }: { uid: string }) {
  const [url, set] = useState("");
  useEffect(() => {
    let live = true;
    set("");
    void invoke<string>("preview", { uid })
      .then((v) => {
        if (live) set(v);
      })
      .catch(() => {});
    return () => {
      live = false;
    };
  }, [uid]);
  return url ? (
    <img className="size-8 rounded object-cover" alt="引用图片" src={url} />
  ) : null;
}

const Outbox = lazy(() => import("./Outbox"));
const submitting = new Set<string>();

const status = {
  sent: "已发送",
  pending: "待确认",
  delivered: "已送达",
  timeout: "未确认",
};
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

function sameRun(prev: Message, m: Message) {
  return (
    !!prev.status === !!m.status &&
    prev.details?.author.id === m.details?.author.id &&
    m.at >= prev.at &&
    m.at - prev.at < 120000 &&
    dateLabel(prev.at) === dateLabel(m.at)
  );
}
const MessageRow = memo(function MessageRow({
  grouped,
  hit,
  gallery,
  selected,
  onMenu,
  act,
  onToggle,
  name,
  thread,
  m,
  query,
  retry,
}: {
  hit: boolean;
  grouped: boolean;
  gallery: boolean;
  selected: boolean | null;
  onMenu: (menu: MenuAt) => void;
  act: Act;
  onToggle: (id: number, range: boolean) => void;
  name: string;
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
  const seat = useSession((s) => s.peers[thread]?.seat);
  const me = seat?.me;
  const sender = m.status ? "我" : m.details?.author.nick || name;
  const [expanded, setExpanded] = useState(false);
  const [unfolded, unfold] = useState(false);
  const body = expanded && m.original_text ? m.original_text : m.text;
  const transcript = useMemo(
    () =>
      query || m.transfer || m.recalled || selected !== null
        ? null
        : parseTranscript(body),
    [body, query, m.transfer, m.recalled, selected],
  );
  const preview = useMemo(() => {
    if (query || m.transfer || m.recalled) return body;
    const lines = body.split("\n", 13);
    const start = lines.length > 12 ? lines.slice(0, 12).join("\n") : body;
    return start.length > 600
      ? Array.from(start).slice(0, 600).join("")
      : start;
  }, [body, query, m.transfer, m.recalled]);
  const folded = !unfolded && preview !== body;
  const index = query ? m.text.toLowerCase().indexOf(query.toLowerCase()) : -1;
  const Status =
    m.status === "timeout"
      ? CircleAlert
      : m.status === "pending"
        ? Clock
        : CheckCheck;
  return (
    <div
      className="line"
      data-match={hit}
      data-grouped={grouped}
      data-mine={m.status !== null}
      data-id={m.id}
      data-checked={!!selected}
      onContextMenu={(e) => {
        e.preventDefault();
        if (selected === null)
          onMenu({ x: e.clientX, y: e.clientY, message: m });
      }}
      onClickCapture={(e) => {
        if (selected !== null) {
          e.preventDefault();
          e.stopPropagation();
          if (!m.recalled) onToggle(m.id, e.shiftKey);
        }
      }}
    >
      {!grouped && !m.recalled && !gallery && (
        <span
          aria-hidden="true"
          className="message-face"
          data-tone={m.status ? "self" : avatarTone(sender)}
        >
          {m.status ? <Portrait /> : Array.from(sender)[0]}
        </span>
      )}
      {selected !== null && !m.recalled && (
        <button
          role="checkbox"
          aria-label={"选择消息 " + m.id}
          aria-checked={selected}
          className="choice-dot"
        >
          {selected ? "✓" : ""}
        </button>
      )}
      {m.details &&
        !m.status &&
        (!grouped || (me && m.details.mentions.includes(me))) && (
          <div className="group-author">
            {m.details.author.nick}
            {me && m.details.mentions.includes(me) && <b>@我</b>}
          </div>
        )}
      {m.recalled ? (
        <span className="recalled">消息已撤回</span>
      ) : m.transfer ? (
        gallery ? (
          <ImagePreview item={latest ?? m.transfer} />
        ) : (
          <FileCard thread={thread} item={latest ?? m.transfer} />
        )
      ) : (
        <div
          className="bubble"
          onDoubleClick={(e) => {
            if (
              selected === null &&
              !(e.target as Element).closest("button,a")
            ) {
              window.getSelection()?.removeAllRanges();
              act("copy", [m]);
            }
          }}
        >
          {m.quote && (
            <button
              className="quoted"
              disabled={!m.quote.target}
              title={m.quote.target ? "定位原消息" : "本机没有对应的原消息"}
              onClick={() =>
                m.quote?.target &&
                useSession.getState().locate(thread, m.quote.target)
              }
            >
              <b>{m.quote.mine ? "我" : m.details?.reply?.name || name}</b>
              <span>{m.quote.excerpt}</span>
            </button>
          )}
          {transcript ? (
            <TranscriptCard data={transcript} />
          ) : index < 0 ? (
            folded ? (
              preview + "…"
            ) : (
              body
            )
          ) : (
            <>
              {body.slice(0, index)}
              <mark>{body.slice(index, index + query.length)}</mark>
              {body.slice(index + query.length)}
            </>
          )}
          {!transcript && preview !== body && (
            <button
              className="fold-toggle"
              aria-expanded={!folded}
              onClick={() => unfold(!unfolded)}
            >
              {folded ? "展开全文" : "收起全文"}
            </button>
          )}
        </div>
      )}
      <small
        data-status={m.transfer ? null : m.status}
        title={new Date(m.at).toLocaleString()}
      >
        {m.starred && <Star className="gold" aria-label="已收藏" />}
        {(!grouped || m.status || m.starred) && clock.format(m.at)}
        {m.original_text && !m.recalled && selected === null && (
          <button
            type="button"
            className="original-toggle"
            aria-expanded={expanded}
            title={
              expanded
                ? "收起内网通推广后缀"
                : "已隐藏内网通推广后缀，查看完整消息"
            }
            onClick={() => setExpanded((value) => !value)}
          >
            {expanded ? "收起原文" : "查看原文"}
          </button>
        )}
        {selected === null && !m.recalled && (
          <span className="line-tools">
            <button
              aria-label="快捷复制"
              title={m.transfer ? "复制文件名" : "复制"}
              onClick={() => act("copy", [m])}
            >
              <Copy />
            </button>
            <button
              aria-label="引用消息"
              title="引用"
              onClick={() => act("reply", [m])}
            >
              <Reply />
            </button>
            {(!m.transfer ||
              (!m.transfer.folder && m.transfer.stage === "completed")) && (
              <button
                aria-label="快捷转发"
                title="转发"
                onClick={() => act("forward", [m])}
              >
                <Forward />
              </button>
            )}
            {mayRecall(m, !!seat?.native) && (
              <button
                aria-label="快捷撤回"
                title="撤回"
                onClick={() => act("recall", [m])}
              >
                <Undo2 />
              </button>
            )}
            <button
              aria-label="消息操作"
              title="更多"
              onClick={(e) => {
                const rect = e.currentTarget.getBoundingClientRect();
                onMenu({ x: rect.left, y: rect.bottom, message: m });
              }}
            >
              <Ellipsis />
            </button>
          </span>
        )}
        {!m.recalled && m.status && m.details && (
          <DeliveryInfo m={m} thread={thread} />
        )}
        {!m.recalled && !m.details && m.status && !m.transfer && (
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
});

export function Conversation({
  contact: p,
  onBack,
  onFiles,
  covered,
}: {
  contact: Contact;
  onBack: () => void;
  onFiles: (recovery?: boolean) => void;
  covered: boolean;
}) {
  const draft = useDrafts((s) => s.entries[p.key]);
  const draftError = useDrafts((s) => s.error);
  const update = useDrafts((s) => s.update);
  const text = draft?.text || "";
  const reply = draft?.reply;
  const [revision, revise] = useState(0);
  const [panel, setPanel] = useState(false);
  const [roster, setRoster] = useState(false);
  const rosterButton = useRef<HTMLButtonElement>(null);
  const [saved, setSaved] = useState("");
  useEffect(() => {
    if (!saved) return;
    const id = setTimeout(() => setSaved(""), 2200);
    return () => clearTimeout(id);
  }, [saved]);
  const [outbox, setOutbox] = useState(false);
  const canQueue =
    !p.seat &&
    (p.key === "local:echo"
      ? !!p.fingerprint && !p.native_chat && p.addr.startsWith("127.")
      : !!p.fingerprint ||
        (p.client === "内网通" && /^[a-f0-9]{32}$/i.test(p.nwt_uid ?? "")));
  const queue = useQueuedItems(
    canQueue && !outbox && !covered ? p.key : undefined,
  );
  // Submitted offers already have a live file card in the timeline.
  const pendingMessages = queue.filter(
    (item) => !item.file || item.state !== "sending",
  );
  const lastQueued = pendingMessages.at(-1)?.id;
  const imageScope = p.seat?.native
    ? p.seat.room.id
    : p.seat
      ? undefined
      : p.nwt_uid;
  const [policy, setPolicy] = useState(false);
  const [menu, setMenu] = useState<MenuAt | null>(null);
  const closeMenu = useCallback(() => setMenu(null), []);
  const [reminder, schedule] = useState<number | null>(null);
  const [prompt, setPrompt] = useState<Prompt | null>(null);
  const [checks, setChecks] = useState<number[] | null>(null);
  const toggle = useCallback((id: number, range: boolean) => {
    const visible = useSession
      .getState()
      .page.messages.filter((m) => !m.recalled)
      .map((m) => m.id);
    setChecks((old) => {
      if (!old) return null;
      const next = old.filter((n) => visible.includes(n));
      const anchor = next.at(-1);
      if (range && anchor !== undefined) {
        const from = visible.indexOf(anchor),
          to = visible.indexOf(id);
        if (to >= 0) {
          const span = visible.slice(
            Math.min(from, to),
            Math.max(from, to) + 1,
          );
          if (to < from) span.reverse();
          return [...new Set([...next, ...span])].slice(0, 20);
        }
      }
      if (next.includes(id)) return next.filter((n) => n !== id);
      return next.length < 20 ? [...next, id] : next;
    });
  }, []);
  const [unsupported, setUnsupported] = useState("");
  const legacy = p.online && !p.native_chat && p.charset === "Gbk";
  const checkText = legacy ? (reply?.excerpt || "") + text : "";
  useEffect(() => {
    if (!checkText) return;
    let active = true;
    const timer = setTimeout(() => {
      void invoke<boolean>("can_encode", { text: checkText, charset: "Gbk" })
        .then((ok) => {
          if (active) setUnsupported(ok ? "" : checkText);
        })
        .catch(() => {});
    }, 130);
    return () => {
      active = false;
      clearTimeout(timer);
    };
  }, [checkText]);
  const tooLong =
    (!p.online || p.native_chat || !!p.seat?.native) &&
    Array.from(text).length +
      (reply ? Array.from(reply.excerpt).length + 3 : 0) >
      4096;
  const incompatible = !!checkText && unsupported === checkText;
  const [sending, setSending] = useState(false);
  const [automatic, setAutomatic] = useState(false);
  useEffect(() => {
    if (!text.trim() || draft?.parts || !p.online) setAutomatic(false);
  }, [text, draft?.parts, p.online]);
  useEffect(() => setAutomatic(false), [p.key, p.seat?.room.version]);
  const [retry, setRetry] = useState<Message | null>(null);
  const [searching, setSearching] = useState(false);
  const [hit, setHit] = useState<number | null>(null);
  const [filter, setFilter] = useState("");
  const [openingUnread] = useState(() => p.first_unread);
  const firstUnread = openingUnread ?? p.first_unread;
  const [atBottom, setBottom] = useState(true);
  const viewport = useRef<HTMLDivElement>(null);
  const oldHeight = useRef<number | null>(null);
  const {
    send,
    page,
    loading,
    load,
    query,
    read,
    mode,
    busy,
    connect,
    anchor,
    manage,
    muted,
    peers,
    select,
  } = useSession();
  const relocated =
    !p.online && p.nwt_uid && !p.changed
      ? Object.values(peers).find(
          (other) =>
            other.online &&
            !other.changed &&
            other.nwt_uid === p.nwt_uid &&
            other.addr !== p.addr,
        )
      : undefined;
  const offline = !p.online && canQueue && !p.changed && !relocated;
  const last = page.messages.at(-1)?.id;
  const lastStage = page.messages.at(-1)?.transfer?.stage;
  const silent = muted.includes(p.key);
  const peerName = displayName(p);
  const act = useCallback<Act>(
    (action, items) => {
      setMenu(null);
      const key = p.key;
      const person = useSession.getState().peers[key];
      const current = useDrafts.getState().entries[key];
      const fail = (error: unknown) =>
        useSession.setState({ error: String(error) });
      if (action === "pin") {
        const id = items[0].id;
        const pinned = !usePersonal
          .getState()
          .marks.some((r) => r.id === id && r.pinned);
        void mark(key, id, { kind: "pin", pinned }).catch(fail);
        return;
      }
      if (action === "remind") {
        schedule(items[0].id);
        return;
      }
      if (action === "outbox") {
        setOutbox(true);
        return;
      }
      if (action === "unread") {
        void invoke<number>("mark_unread", { key })
          .then((id) => {
            const state = useSession.getState();
            if (state.selected === key) state.select("");
            useSession.setState((s) => {
              const current = s.peers[key];
              return !current
                ? s
                : {
                    peers: {
                      ...s.peers,
                      [key]: {
                        ...current,
                        unread: Math.max(1, current.unread),
                        first_unread: current.first_unread ?? id,
                      },
                    },
                  };
            });
          })
          .catch(fail);
        return;
      }
      if (action === "images") {
        setPolicy(true);
        return;
      }
      if (action === "sticker") {
        void favoriteImage(items[0].transfer!.uid)
          .then(() => setSaved("已添加到自定义表情"))
          .catch(fail);
        return;
      }
      if (action === "select") {
        setChecks([items[0].id]);
        return;
      }
      if (action === "cancel") {
        void invoke("cancel_file", { uid: items[0].transfer!.uid }).catch(fail);
        return;
      }
      if (action === "copy") {
        void navigator.clipboard
          .writeText(
            items.map((m) => m.transfer?.file.name || m.text).join("\n"),
          )
          .then(() => setSaved("已复制"))
          .catch(fail);
        setChecks(null);
        return;
      }
      if (action === "reply") {
        const m = items[0];
        update(
          person,
          current?.text || "",
          {
            id: m.id,
            mine: m.status !== null,
            name: m.details?.author.nick,
            image:
              m.transfer &&
              isImage(m.transfer) &&
              m.transfer.stage === "completed"
                ? m.transfer.uid
                : undefined,
            excerpt: Array.from(
              (m.transfer ? m.transfer.file.name : m.text).replace(
                /[\r\n]/g,
                " ",
              ),
            )
              .slice(0, 120)
              .join(""),
          },
          current?.parts,
        );
        setSearching(false);
        setFilter("");
        setChecks(null);
        if (useSession.getState().query || useSession.getState().anchor)
          void load("");
        requestAnimationFrame(() =>
          document
            .querySelector<HTMLElement>('footer [role="textbox"]')
            ?.focus(),
        );
        return;
      }
      if (action === "star") {
        void manage(key, {
          action,
          ids: items.map((m) => m.id),
          value: !items.every((m) => m.starred),
        }).catch(fail);
        setChecks(null);
        return;
      }
      if (action === "mute") {
        void manage(key, { action, value: !silent }).catch(fail);
        return;
      }
      setPrompt({ action, items, through: person.last?.id || 0 });
    },
    [p.key, manage, silent, load, update],
  );
  const canSend =
    !!(text.trim() || draft?.parts) &&
    !incompatible &&
    !tooLong &&
    ((p.online && canText(p)) || (offline && !reply && !draft?.parts)) &&
    !p.changed &&
    !sending &&
    !busy;
  const canRetry =
    !!mode && p.online && canText(p) && !p.changed && !sending && !busy;
  // Avoid regrouping the entire loaded history on every editor keystroke.
  const timeline = useMemo(() => {
    const messages = page.messages;
    const photo = (m: Message) =>
      !query &&
      !m.recalled &&
      m.transfer?.file.image &&
      isImage(m.transfer) &&
      m.transfer.stage === "completed" &&
      m.transfer.file.size <= 16 * 1024 * 1024;
    const rows = [];
    for (let i = 0; i < messages.length; i++) {
      const first = messages[i];
      const prev = messages[i - 1];
      const date = dateLabel(first.at);
      const unread = firstUnread === first.id && !query;
      const same = prev && !query && !unread && sameRun(prev, first);
      const doc = directDocument(first);
      const shared =
        same &&
        (doc
          ? doc === directDocument(prev)
          : !!first.details?.document &&
            first.details.document === prev.details?.document);
      if (
        shared &&
        prev.recalled &&
        first.recalled &&
        !checks &&
        anchor !== first.id
      )
        continue;
      const run = [first];
      if (doc && !first.recalled && !query) {
        while (i + 1 < messages.length) {
          const next = messages[i + 1];
          if (
            next.recalled ||
            firstUnread === next.id ||
            !sameRun(first, next) ||
            directDocument(next) !== doc
          )
            break;
          run.push(next);
          i++;
        }
      } else if (photo(first)) {
        while (i + 1 < messages.length && run.length < 9) {
          const next = messages[i + 1];
          if (
            !photo(next) ||
            directDocument(next) ||
            firstUnread === next.id ||
            !sameRun(first, next)
          )
            break;
          run.push(next);
          i++;
        }
      }
      const gallery = run.length > 1 && run.length <= 9 && run.every(photo);
      const grouped =
        same &&
        !first.recalled &&
        !prev.recalled &&
        (shared || (!first.transfer && !prev.transfer));
      const items = run.map((m, j) => (
        <MessageRow
          key={m.id}
          grouped={j > 0 || !!grouped}
          gallery={gallery}
          thread={p.key}
          name={peerName}
          selected={checks ? checks.includes(m.id) : null}
          onToggle={toggle}
          onMenu={setMenu}
          act={act}
          m={m}
          query={query}
          hit={!!query && hit === m.id}
          retry={canRetry ? setRetry : undefined}
        />
      ));
      rows.push(
        <Fragment key={first.id}>
          {(!prev ||
            date !== dateLabel(prev.at) ||
            first.at - prev.at >= 300000) && (
            <time className="date-line">
              {date} {clock.format(first.at)}
            </time>
          )}
          {unread && <div className="unread-divider">以下为未读消息</div>}
          {gallery ? (
            <div
              className="photo-series"
              data-count={run.length}
              data-mine={!!first.status}
            >
              {items}
            </div>
          ) : run.length > 1 ? (
            <div className="direct-document" data-mine={!!first.status}>
              {items}
            </div>
          ) : (
            items
          )}
        </Fragment>,
      );
    }
    return anchor || checks || query ? rows : windowHistory(rows);
  }, [
    page.messages,
    query,
    hit,
    firstUnread,
    checks,
    anchor,
    p.key,
    peerName,
    toggle,
    act,
    canRetry,
  ]);
  async function resend() {
    if (!canRetry || !retry || retry.transfer || retry.status !== "timeout")
      return;
    setSending(true);
    // Keep the original receipt and the editor draft. The new packet has its own ID.
    if (
      await send(
        p.key,
        retry.quote && !retry.quote.target
          ? "> " + retry.quote.excerpt + "\n" + retry.text
          : retry.text,
        retry.quote?.target || undefined,
      )
    ) {
      if (searching) closeSearch();
      jump();
    }
    setRetry(null);
    setSending(false);
  }
  async function submit() {
    if (
      !canSend ||
      !draft ||
      draft.parts ||
      submitting.has(p.key) ||
      useDrafts.getState().entries[p.key] !== draft ||
      useSession.getState().selected !== p.key
    )
      return;
    submitting.add(p.key);
    setSending(true);
    try {
      if (offline) {
        await invoke("enqueue_text", {
          key: p.key,
          peer: peerInfo(p),
          text,
          schedule: { id: null, manual: false, ttl: 0 },
        });
      } else if (!(await send(p.key, text, reply?.id, !!p.seat && automatic)))
        return;
      setAutomatic(false);
      if (useDrafts.getState().entries[p.key] === draft) update(p, "");
      if (useSession.getState().selected === p.key) jump();
    } catch (error) {
      useSession.setState({ error: String(error) });
    } finally {
      submitting.delete(p.key);
      setSending(false);
    }
  }
  function jump() {
    if (anchor) void load("");
    const el = viewport.current;
    if (el) el.scrollTop = el.scrollHeight;
    setBottom(true);
  }
  function stepHit(direction: number) {
    const results = page.messages;
    if (!query || loading || !results.length || filter.trim() !== query) return;
    const current = results.findIndex((m) => m.id === hit);
    const start =
      current < 0
        ? direction > 0
          ? 0
          : results.length - 1
        : (current + results.length + direction) % results.length;
    const id = results[start].id;
    setHit(id);
    viewport.current
      ?.querySelector<HTMLElement>('[data-id="' + id + '"]')
      ?.scrollIntoView({ block: "center" });
  }
  function closeSearch() {
    setHit(null);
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
    // locate publishes the anchor and its page together. Paging forward
    // must not scroll the user back to the original entry.
    if (!anchor) return;
    const el = viewport.current?.querySelector<HTMLElement>(
      '[data-id="' + anchor + '"]',
    );
    if (!el) return;
    el.scrollIntoView({ block: "center" });
    el.classList.add("located");
    const timer = setTimeout(() => el.classList.remove("located"), 2600);
    return () => {
      clearTimeout(timer);
      el.classList.remove("located");
    };
  }, [anchor]);
  useLayoutEffect(() => {
    if (loading || (anchor && !oldHeight.current)) return;
    const el = viewport.current;
    if (!el) return;
    if (oldHeight.current !== null) {
      el.scrollTop += el.scrollHeight - oldHeight.current;
      oldHeight.current = null;
    } else if (atBottom) {
      el.scrollTop = el.scrollHeight;
    }
  }, [last, lastStage, lastQueued, loading, atBottom, anchor]);
  useLayoutEffect(() => {
    const el = viewport.current;
    if (!el || !atBottom || anchor || loading || query) return;
    const observer = new ResizeObserver(() => {
      if (oldHeight.current === null) el.scrollTop = el.scrollHeight;
    });
    observer.observe(el);
    const loaded = (e: Event) => {
      if (e.target instanceof HTMLImageElement && oldHeight.current === null)
        el.scrollTop = el.scrollHeight;
    };
    el.addEventListener("load", loaded, true);
    return () => {
      observer.disconnect();
      el.removeEventListener("load", loaded, true);
    };
  }, [atBottom, anchor, loading, query]);
  useEffect(() => {
    if (
      !last ||
      anchor ||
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
    anchor,
    p.last?.id,
    covered,
    searching,
    atBottom,
    loading,
  ]);
  return (
    <div className="timeline-shell">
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
              {displayName(p)}{" "}
              {silent && (
                <BellOff
                  aria-label="消息免打扰"
                  className="inline size-4 text-muted-foreground"
                />
              )}
            </h2>
            <div className="peer-security">
              <p
                className="truncate"
                title={p.seat ? groupType(p.seat) : displayEndpoint(p)}
              >
                <i
                  data-active={p.online && !p.changed && canText(p)}
                  data-pending={p.online && !canText(p)}
                />
                {p.seat ? (
                  joined(p.seat).length +
                  " 位成员 · " +
                  (p.online
                    ? groupType(p.seat)
                    : groupType(p.seat) + " · " + groupStatus(p.seat)) +
                  " · 群聊未端到端加密"
                ) : (
                  <>
                    {p.online
                      ? p.native_chat
                        ? "内网通 · " + discoveryLabel(p)
                        : p.discovery_only
                          ? "内网通 · " + discoveryLabel(p)
                          : p.client
                      : "离线"}{" "}
                    · {p.key === "local:echo" ? "本机测试" : displayEndpoint(p)}
                    {canText(p) && " · " + charset(p)}
                  </>
                )}
              </p>
              {!p.seat && canText(p) && <DeviceBadge key={p.key} person={p} />}
            </div>
          </div>
          {p.seat?.state === "active" && (
            <Button
              size="icon"
              variant="ghost"
              ref={rosterButton}
              aria-label="切换群成员侧栏"
              title="切换群成员侧栏"
              aria-pressed={roster}
              onClick={() => setRoster(!roster)}
            >
              <PanelRight />
            </Button>
          )}
          {p.seat ? (
            <Button
              variant="ghost"
              size="icon"
              aria-label="群成员与管理"
              title="群成员与管理"
              onClick={() => setPanel(true)}
            >
              <UsersRound />
            </Button>
          ) : (
            <ContactEditor person={p} />
          )}
          <Button
            variant="ghost"
            size="icon"
            title="聊天文件"
            aria-label="聊天文件"
            onClick={() => onFiles()}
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
          <Button
            size="icon"
            variant="ghost"
            aria-label="会话设置"
            title="会话设置"
            onClick={(e) => {
              const rect = e.currentTarget.getBoundingClientRect();
              setMenu({ x: rect.left, y: rect.bottom });
            }}
          >
            <Ellipsis />
          </Button>
        </header>
        <Pinned thread={p.key} />
        {reminder !== null && (
          <Schedule thread={p.key} id={reminder} close={() => schedule(null)} />
        )}
        {p.online &&
          !p.seat &&
          (canQueue && !outbox && !covered ? (
            <ContactHint
              key={p.key}
              person={p}
              items={queue}
              open={() => onFiles(true)}
              queue={() => setOutbox(true)}
            />
          ) : (
            <RecoveryHint person={p} open={() => onFiles(true)} />
          ))}
        {p.nwt_uid && (
          <MoveHint person={p} refresh={() => revise((n) => n + 1)} />
        )}
        {saved && (
          <small className="saved-sticker" role="status">
            {saved}
          </small>
        )}
        {panel && p.seat && (
          <RoomPanel seat={p.seat} close={() => setPanel(false)} />
        )}
        {p.seat?.room.announcement && (
          <button className="room-pin" onClick={() => setPanel(true)}>
            <Pin />
            群公告<span className="truncate">{p.seat.room.announcement}</span>
          </button>
        )}
        {outbox && canQueue && (
          <Suspense fallback={null}>
            <Outbox person={p} close={() => setOutbox(false)} />
          </Suspense>
        )}
        {policy && imageScope && (
          <ImagePolicy
            thread={p.key}
            scope={imageScope}
            close={() => setPolicy(false)}
          />
        )}
        {menu && (
          <Popup
            nativeRoom={!!p.seat?.native}
            images={!!imageScope}
            outbox={canQueue}
            at={menu}
            act={act}
            close={closeMenu}
            muted={silent}
          />
        )}
        {prompt && (
          <ConfirmAction
            prompt={prompt}
            person={p}
            close={() => {
              setPrompt(null);
              setChecks(null);
            }}
          />
        )}
        {searching && (
          <div className="history-search">
            <HistoryDate thread={p.key} at={p.last?.at} />
            <Input
              autoFocus
              type="search"
              aria-label="查找当前会话"
              placeholder="查找当前会话中的消息"
              value={filter}
              onChange={(e) => {
                setHit(null);
                setFilter(e.target.value);
              }}
              onKeyDown={(e) => {
                if (e.nativeEvent.isComposing) return;
                if (e.key === "Escape") closeSearch();
                if (e.key === "Enter") stepHit(e.shiftKey ? -1 : 1);
              }}
            />
            <small aria-live="polite">
              {loading
                ? "查找中…"
                : query
                  ? (hit !== null && page.messages.some((m) => m.id === hit)
                      ? page.messages.findIndex((m) => m.id === hit) + 1 + "/"
                      : "") +
                    page.messages.length +
                    (page.more ? "+" : "") +
                    " 条"
                  : "全部记录"}
            </small>
            {query && !loading && page.messages.length > 0 && (
              <>
                <Button
                  size="icon-sm"
                  variant="ghost"
                  aria-label="上个搜索结果"
                  title="Shift + Enter"
                  onClick={() => stepHit(-1)}
                >
                  <ChevronUp />
                </Button>
                <Button
                  size="icon-sm"
                  variant="ghost"
                  aria-label="下个搜索结果"
                  title="Enter"
                  onClick={() => stepHit(1)}
                >
                  <ChevronDown />
                </Button>
              </>
            )}
          </div>
        )}
        {firstUnread && !anchor && !query && last && firstUnread < last && (
          <button
            className="jump-unread"
            onClick={() => {
              const el = viewport.current?.querySelector<HTMLElement>(
                '[data-id="' + firstUnread + '"]',
              );
              if (el) el.scrollIntoView({ block: "center" });
              else void useSession.getState().locate(p.key, firstUnread);
            }}
          >
            {p.mentioned ? "有人 @ 我 · " : ""}跳到首条未读
          </button>
        )}
        <div
          className="messages"
          role="log"
          ref={viewport}
          onScroll={(e) => {
            const el = e.currentTarget;
            setBottom(el.scrollHeight - el.scrollTop - el.clientHeight < 36);
            if (
              el.scrollTop < 56 &&
              el.scrollHeight > el.clientHeight &&
              !anchor &&
              !loading &&
              page.more &&
              oldHeight.current === null
            ) {
              oldHeight.current = el.scrollHeight;
              void load(query, true);
            }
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
          {!page.messages.length &&
            (!pendingMessages.length || query || anchor) && (
              <Empty>
                {loading ? (
                  "正在读取记录…"
                ) : query ? (
                  "没有匹配的聊天记录"
                ) : !p.seat &&
                  (!canText(p) || (!p.online && p.client === "内网通")) ? (
                  <div className="device-summary">
                    <span>
                      <Monitor className="size-7" />
                    </span>
                    <strong>
                      {p.online
                        ? p.native_profile
                          ? "已收到内网通名片"
                          : "已发现内网通设备"
                        : "联系人已离线"}
                    </strong>
                    <p>
                      {department(p) || "内网通"} · {p.addr.split(":")[0]}
                    </p>
                    {!p.online && !!p.lastSeen && (
                      <small>
                        最近在线 ·{" "}
                        {new Date(p.lastSeen).toLocaleString("zh-CN", {
                          hour12: false,
                        })}
                      </small>
                    )}
                    {p.online && (
                      <small>
                        {p.native_profile
                          ? "对方离线后，仍可在联系人中查看这张名片。"
                          : "尚未收到原生名片。若一直只显示 IP，请检查 UDP 9012。"}
                      </small>
                    )}
                  </div>
                ) : (
                  "发送第一条消息"
                )}
              </Empty>
            )}
          {timeline}
          {!query &&
            !anchor &&
            pendingMessages.map((item) => (
              <QueuedMessage
                key={"queued-" + item.id}
                item={item}
                person={p}
                open={() => setOutbox(true)}
              />
            ))}
          {!!anchor && last != null && last < (p.last?.id ?? 0) && (
            <Button
              variant="ghost"
              size="sm"
              className="self-center"
              disabled={loading}
              onClick={() => void useSession.getState().later()}
            >
              加载后续消息
            </Button>
          )}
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
                    ? displayName(p) +
                      " 可能已经收到原消息。确认后会再发送一次。"
                    : "联系人已离线，暂时无法重发。"}
                </DialogDescription>
              </DialogHeader>
              <blockquote className="max-h-[30dvh] overflow-auto rounded-lg bg-muted p-3 whitespace-pre-wrap wrap-anywhere">
                {retry.quote && "> " + retry.quote.excerpt + "\n"}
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
        {(!atBottom || !!anchor) && !searching && (
          <Button className="jump" variant="outline" size="sm" onClick={jump}>
            <ArrowDown data-icon="inline-start" />
            {p.unread ? p.unread + " 条未读" : "回到最新"}
          </Button>
        )}
        {checks ? (
          <SelectionBar
            act={act}
            items={page.messages.filter(
              (m) => !m.recalled && checks.includes(m.id),
            )}
            close={() => setChecks(null)}
          />
        ) : (
          !searching &&
          (p.changed ? (
            <div className="offline-panel" role="alert">
              设备身份有变，已暂停收发。请先核对指纹。
            </div>
          ) : p.online && !canText(p) ? (
            <div className="offline-panel nwt-pending" role="status">
              暂未建立原生文字连接。请检查 UDP 9012 后刷新联系人。
            </div>
          ) : p.online || offline ? (
            <Suspense fallback={<footer>正在加载编辑器…</footer>}>
              <Composer
                key={
                  p.key +
                  (!p.online || !canFiles(p) ? ":text" : ":full") +
                  ":" +
                  revision
                }
                contact={p}
                jump={jump}
                submit={submit}
                sending={sending}
                canSend={canSend}
                offlineFileSlots={
                  offline && p.key !== "local:echo"
                    ? 32 - queue.length
                    : undefined
                }
              >
                {offline && (reply || draft?.parts || !mode) && (
                  <section className="flex flex-wrap gap-2 items-center px-1 pb-1 text-xs text-muted-foreground">
                    {reply ? (
                      <span>离线时请取消引用后发送</span>
                    ) : (
                      draft?.parts && (
                        <span>草稿附件需重新选择或等待对方上线</span>
                      )
                    )}
                    {!mode && (
                      <button
                        className="retry-message"
                        disabled={busy}
                        onClick={() =>
                          connect(p.key === "local:echo" ? "local" : "lan")
                        }
                      >
                        {p.key === "local:echo" ? "本机测试" : "开始发现"}
                      </button>
                    )}
                  </section>
                )}
                {p.seat && !draft?.parts && !!text.trim() && (
                  <label className="flex items-center gap-2 px-1 pb-1 text-xs text-muted-foreground">
                    <input
                      type="checkbox"
                      checked={automatic}
                      disabled={sending}
                      onChange={(e) => setAutomatic(e.target.checked)}
                    />
                    仅本条群文字 · 24 小时内自动补发
                  </label>
                )}
                {reply && (
                  <section className="reply-draft">
                    {reply.image && <ReplyImage uid={reply.image} />}
                    <p className="truncate">
                      <b>
                        回复 {reply.mine ? "我" : reply.name || displayName(p)}
                      </b>
                      　{reply.excerpt}
                    </p>
                    <button
                      aria-label="取消引用"
                      onClick={() => update(p, text, undefined, draft?.parts)}
                    >
                      <X className="size-4" />
                    </button>
                  </section>
                )}
                {reply && p.online && !p.replies && (
                  <p className="hint">引用将转为普通文字。</p>
                )}
                {tooLong && (
                  <p role="status" className="file-error">
                    {offline ? "离线文字" : "原生文字"}最多 4096 个字符
                    {reply ? "（含引用）" : ""}，请分条发送。
                  </p>
                )}
                {incompatible && (
                  <p role="status" className="file-error">
                    对方使用 GBK，含无法发送的字符。
                  </p>
                )}
                {draftError && (
                  <p role="status" className="file-error">
                    {draftError}
                  </p>
                )}
              </Composer>
            </Suspense>
          ) : (
            <div className="offline-panel">
              <small>
                {p.seat
                  ? p.seat.state === "active"
                    ? waitingForOwner(p.seat) && mode === "lan"
                      ? "等待群主上线并同步成员名单"
                      : "当前连接不可用于此群聊"
                    : states[p.seat.state]
                  : draft
                    ? "联系人已离线，草稿已保留"
                    : mode
                      ? "联系人已离线"
                      : "正在查看本地聊天记录"}
              </small>
              {relocated && (
                <Button
                  variant="outline"
                  size="sm"
                  title="设备标识相同，发送前请核对对方身份"
                  onClick={() => select(relocated.key)}
                >
                  查看新地址 {relocated.addr.split(":")[0]}
                </Button>
              )}
              {p.seat && waitingForOwner(p.seat) && mode === "lan" && (
                <Button size="sm" onClick={() => setPanel(true)}>
                  查看群成员
                </Button>
              )}
              {p.seat && p.seat.state === "invited" && (
                <Button size="sm" onClick={() => setPanel(true)}>
                  查看邀请
                </Button>
              )}
              {!mode && (
                <Button
                  variant="outline"
                  size="sm"
                  disabled={busy}
                  onClick={() =>
                    connect(
                      (p.seat ? localRoom(p.seat) : p.key === "local:echo")
                        ? "local"
                        : "lan",
                    )
                  }
                >
                  {(p.seat ? localRoom(p.seat) : p.key === "local:echo")
                    ? "本机测试"
                    : "开始发现"}
                </Button>
              )}
            </div>
          ))
        )}
      </article>
      {roster && p.seat?.state === "active" && (
        <GroupRoster
          seat={p.seat}
          close={() => {
            setRoster(false);
            rosterButton.current?.focus();
          }}
          manage={() => setPanel(true)}
        />
      )}
    </div>
  );
}
