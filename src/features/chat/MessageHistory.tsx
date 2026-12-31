import { HistoryDate } from "@/features/history/HistoryDate";
import { QueuedMessage, type Item } from "./QueuedTexts";
import { windowHistory } from "@/lib/historyWindow";
import { department } from "@/lib/contactDirectory";
import {
  collapseMoves,
  groupMessages,
  type TimelineRow,
} from "@/lib/messageTimeline";
import { ChevronUp, ChevronDown, Monitor } from "lucide-react";
import { useMemo, Fragment } from "react";
import { Button } from "@/components/ui/button";
import { Empty } from "@/components/ui/empty";
import { Input } from "@/components/ui/input";
import { type Contact, type Message, type TimelineMark } from "@/types/session";
import { canText, displayName, useSession, useView } from "@/stores/session";
import { messageTime, MessageRow } from "./MessageRow";
import { type ConversationHistory } from "./useConversationHistory";
import { type MessageActions } from "./useMessageActions";

function SearchBar({
  contact,
  history,
}: {
  contact: Contact;
  history: ConversationHistory;
}) {
  const { page, query, loading, search } = history;
  const { filter, setFilter, hit, setHit, stepHit, closeSearch } = search;
  const position =
    hit === null
      ? -1
      : page.messages.findIndex((message) => message.id === hit);
  const count = position >= 0 ? String(position + 1) + "/" : "";
  return (
    <div className="history-search">
      <HistoryDate thread={contact.key} at={contact.last?.at} />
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
            ? count + page.messages.length + (page.more ? "+" : "") + " 条"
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
  );
}

function Moves({ moves }: { moves: TimelineMark[] }) {
  return collapseMoves(moves).map((m) =>
    "secret" in m ? (
      <div
        key={"secret" + m.at + m.secret}
        className="line secret-line"
        data-mine={!!m.mine}
      >
        <div className="bubble">{m.secret}</div>
        <small title="此条消息不保存">
          <time>{messageTime.format(m.at)}</time>
          {m.lost ? "未确认送达" : "不保存"}
        </small>
      </div>
    ) : "mine" in m ? (
      <div key={"shake" + m.at} className="relocation-line shake-line">
        {m.mine ? "你发送了一个振屏" : "对方发送了一个振屏"}
      </div>
    ) : (
      <div key={m.at + m.to} className="relocation-line">
        已从 {m.from} 换到 {m.to}
      </div>
    ),
  );
}

const noShakes: never[] = [];
const noSecrets: never[] = [];

export function MessageHistory({
  contact,
  history,
  actions,
  pendingMessages,
  retry,
}: {
  contact: Contact;
  history: ConversationHistory;
  actions: MessageActions;
  pendingMessages: Item[];
  retry?: (message: Message) => void;
}) {
  const {
    page,
    firstUnread,
    query,
    loading,
    anchor,
    viewport,
    last,
    search,
    onScroll,
    loadOlder,
    jumpUnread,
  } = history;
  const { checks, toggle, setMenu, act, setOutbox } = actions;
  const { searching, hit } = search;
  const peerName = displayName(contact);
  const selecting = checks !== null;
  const filtering = !!query;
  const relocations = useView((s) => s.moves);
  const shakes = useSession((s) => s.shakes[contact.key] ?? noShakes);
  const secrets = useSession((s) => s.secrets[contact.key] ?? noSecrets);
  const allMoves = useMemo(
    () =>
      shakes.length || secrets.length
        ? [...relocations, ...shakes, ...secrets].sort((a, b) => a.at - b.at)
        : relocations,
    [relocations, shakes, secrets],
  );
  const newest = contact.last?.id ?? 0;
  // Only moves inside the loaded range: older ones wait for their page.
  const moves = useMemo(() => {
    const first = page.messages[0];
    const end = page.messages.at(-1);
    const cut = !!anchor && !!end && end.id < newest;
    return filtering
      ? []
      : allMoves.filter(
          (m) =>
            (!page.more || !first || m.at > first.at) &&
            (!cut || m.at <= end.at),
        );
  }, [allMoves, page, anchor, newest, filtering]);
  const rows = useMemo(
    () =>
      groupMessages(page.messages, {
        firstUnread,
        anchor,
        selecting,
        searching: filtering,
        moves,
      }),
    [page.messages, firstUnread, anchor, selecting, filtering, moves],
  );
  const endAt = page.messages.at(-1)?.at;
  const trailing = moves.filter((m) => endAt === undefined || m.at > endAt);
  const timeline = useMemo(() => {
    const selected = checks && new Set(checks);
    function render({
      messages: run,
      grouped,
      gallery,
      unread,
      date,
      moves,
    }: TimelineRow) {
      const first = run[0];
      const items = run.map((m, j) => (
        <MessageRow
          key={m.id}
          grouped={j > 0 || grouped}
          gallery={gallery}
          thread={contact.key}
          name={peerName}
          selected={selected ? selected.has(m.id) : null}
          onToggle={toggle}
          onMenu={setMenu}
          act={act}
          message={m}
          query={query}
          hit={!!query && hit === m.id}
          retry={retry}
        />
      ));
      return (
        <Fragment key={first.id}>
          {moves && <Moves moves={moves} />}
          {date && (
            <time className="date-line">
              {date} {messageTime.format(first.at)}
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
        </Fragment>
      );
    }
    return anchor || checks || query
      ? rows.map(render)
      : windowHistory(rows, render);
  }, [
    rows,
    query,
    hit,
    checks,
    anchor,
    contact.key,
    peerName,
    toggle,
    act,
    retry,
    setMenu,
  ]);
  return (
    <>
      {searching && <SearchBar contact={contact} history={history} />}
      {!!firstUnread && !anchor && !query && !!last && firstUnread < last && (
        <button className="jump-unread" onClick={jumpUnread}>
          {contact.mentioned ? "有人 @ 我 · " : ""}跳到首条未读
        </button>
      )}
      <div className="messages" role="log" ref={viewport} onScroll={onScroll}>
        {page.more && (
          <Button
            variant="ghost"
            size="sm"
            className="self-center"
            disabled={loading}
            onClick={loadOlder}
          >
            {loading ? "加载中…" : "加载更早消息"}
          </Button>
        )}
        {!page.messages.length &&
          (!pendingMessages.length || !!query || !!anchor) && (
            <Empty>
              {loading ? (
                "读取中…"
              ) : query ? (
                "没有匹配的聊天记录"
              ) : !contact.seat &&
                (!canText(contact) ||
                  (!contact.online && contact.client === "内网通")) ? (
                <div className="device-summary">
                  <span>
                    <Monitor className="size-7" />
                  </span>
                  <strong>
                    {contact.online
                      ? contact.native_profile
                        ? "已收到内网通名片"
                        : "已发现内网通设备"
                      : "联系人已离线"}
                  </strong>
                  <p>
                    {department(contact) || "内网通"} ·{" "}
                    {contact.addr.split(":")[0]}
                  </p>
                  {!contact.online && !!contact.lastSeen && (
                    <small>
                      最近在线 ·{" "}
                      {new Date(contact.lastSeen).toLocaleString("zh-CN", {
                        hour12: false,
                      })}
                    </small>
                  )}
                  {contact.online && !contact.native_profile && (
                    <small>未收到名片，检查 UDP 9012</small>
                  )}
                </div>
              ) : (
                "暂无消息"
              )}
            </Empty>
          )}
        {timeline}
        <Moves moves={trailing} />
        {!query &&
          !anchor &&
          pendingMessages.map((item) => (
            <QueuedMessage
              key={"queued-" + item.id}
              item={item}
              person={contact}
              open={() => setOutbox(true)}
            />
          ))}
        {!!anchor && last != null && last < (contact.last?.id ?? 0) && (
          <Button
            variant="ghost"
            size="sm"
            className="self-center"
            disabled={loading}
            onClick={() => void useView.getState().later()}
          >
            加载后续消息
          </Button>
        )}
      </div>
    </>
  );
}
