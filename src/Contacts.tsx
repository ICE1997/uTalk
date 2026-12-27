import { Select } from "./components/ui/select";
import { usePinnedRows } from "./PaneControls";
import { avatarTone, useAppearance } from "./appearance";
import { GroupButtons } from "./RoomActions";
import { groupStatus, joined } from "./rooms";
import { Monitor, UsersRound, CheckCheck } from "lucide-react";
import { useDrafts, type Draft } from "./drafts";
import {
  lazy,
  Suspense,
  useDeferredValue,
  useLayoutEffect,
  useMemo,
  useState,
} from "react";
import { useShallow } from "zustand/react/shallow";
import { useContactSearch } from "./contactSearch";
import { usePendingThreads, pendingReason } from "./pendingThreads";
import { WindowedRows } from "./WindowedRows";
import { DepartmentTree } from "./DepartmentTree";
import "./contactList.css";
import {
  BellOff,
  Clock3,
  RefreshCw,
  Search,
  UserRoundPlus,
  Pin,
  Star,
} from "lucide-react";
import { Button } from "@/components/ui/button";
import { Empty } from "@/components/ui/empty";
import { Input } from "@/components/ui/input";
import { Separator } from "@/components/ui/separator";
import {
  directoryContacts,
  nativeStatus,
  discoveryLabel,
  canText,
  belongsToGroup,
  type Contact,
  categories,
  displayName,
  useSession,
} from "./session";

const Outbox = lazy(() => import("./Outbox"));
const collate = new Intl.Collator("zh-CN", { numeric: true });
const formatTime = new Intl.DateTimeFormat("zh-CN", {
  hour: "2-digit",
  minute: "2-digit",
  hour12: false,
});
const formatDate = new Intl.DateTimeFormat("zh-CN", {
  month: "numeric",
  day: "numeric",
});
const filters = [
  ["全部", "全部会话"],
  ["未读", "只看未读"],
  ["@ 我", "只看 @ 我"],
  ["待处理", "只看待处理"],
] as const;
type Filter = (typeof filters)[number][0];
const contactKey = (p: Contact) => p.key;
const rowSize = () => 74;
const noDrafts: Record<string, Draft> = {};
function stamp(at: number) {
  const d = new Date(at);
  return d.toDateString() === new Date().toDateString()
    ? formatTime.format(d)
    : formatDate.format(d);
}

export function Contacts({
  open,
  onSelect,
  onSettings,
  onAdd,
}: {
  open: boolean;
  onSelect: (key: string) => void;
  onSettings: () => void;
  onAdd: () => void;
}) {
  const [query, setQuery] = useState("");
  const [filter, setFilter] = useState<Filter>("全部");
  const [favorite, setFavorite] = useState(false);
  const [presence, setPresence] = useState<"全部" | "在线" | "离线">("全部");
  const [category, setCategory] = useState("");
  const {
    customNick,
    deviceNick,
    mode,
    busy,
    peers,
    tab,
    selected,
    refresh,
    waiting,
  } = useSession(
    useShallow((s) => ({
      customNick: s.customNick,
      deviceNick: s.deviceNick,
      mode: s.mode,
      busy: s.busy,
      peers: s.peers,
      tab: s.tab,
      selected: s.selected,
      refresh: s.refresh,
      waiting: s.waiting,
    })),
  );
  const rooms = tab === "rooms";
  const recent = tab === "recent";
  const drafts = useDrafts((s) => (recent ? s.entries : noDrafts));
  const mutedKeys = useSession((s) => s.muted);
  const muted = useMemo(() => new Set(mutedKeys), [mutedKeys]);
  const grouped = !recent && !rooms;
  // A virtual list can mount with its parent on a cold start. Pass the
  // attached scroll element as state so the first measurement always runs.
  const [viewport, setViewport] = useState<HTMLElement | null>(null);
  const pending = recent && filter === "待处理";
  const { reasons, warning } = usePendingThreads(recent, pending);
  const groups = useMemo(
    () => (grouped ? categories(peers) : []),
    [grouped, peers],
  );
  const selectedGroup = groups.includes(category) ? category : "";
  const hint = rooms ? "搜索群聊" : recent ? "搜索会话" : "搜索联系人或 IP";
  const term = useDeferredValue(query.trim());
  const matches = useContactSearch(term, recent);
  // A queue with no previous messages or saved contact may be the only
  // reference left after restart. Keep it out of the actual peer list.
  const [missingKey, review] = useState<string>();
  const missing = useMemo(
    () =>
      pending && !term
        ? Array.from(reasons.keys()).filter(
            (key) =>
              reasons.get(key) === "待发送" &&
              !peers[key] &&
              !key.startsWith("room:"),
          )
        : [],
    [pending, term, reasons, peers],
  );
  useLayoutEffect(() => {
    if (viewport) viewport.scrollTop = 0;
  }, [viewport, term, filter, presence, favorite, selectedGroup]);
  const entries = useMemo(
    () => (grouped ? directoryContacts(peers) : Object.values(peers)),
    [peers, grouped],
  );
  const candidates = useMemo(
    () =>
      entries.filter(
        (p) =>
          (rooms
            ? !!p.seat
            : recent
              ? !p.hidden &&
                (pending
                  ? drafts[p.key] || pendingReason(p, reasons)
                  : p.last || drafts[p.key] || reasons.get(p.key) === "待发送")
              : true) &&
          (!favorite || p.details?.favorite) &&
          (!selectedGroup || belongsToGroup(p, selectedGroup)) &&
          (filter !== "未读" || p.unread > 0) &&
          (filter !== "@ 我" || (p.unread > 0 && p.mentioned)) &&
          matches(p),
      ),
    [
      entries,
      rooms,
      recent,
      drafts,
      favorite,
      selectedGroup,
      filter,
      pending,
      reasons,
      matches,
    ],
  );
  const active = useMemo(
    () => (grouped ? candidates.reduce((n, p) => n + Number(p.online), 0) : 0),
    [candidates, grouped],
  );
  const pins = useAppearance((s) => s.pins);
  const ranks = useMemo(() => new Map(pins.map((key, i) => [key, i])), [pins]);
  const found = useMemo(
    () =>
      candidates
        .filter(
          (p) => presence === "全部" || p.online === (presence === "在线"),
        )
        .sort((a, b) =>
          recent
            ? Number(!!b.details?.pinned) - Number(!!a.details?.pinned) ||
              (a.details?.pinned
                ? (ranks.get(a.key) ?? -1) - (ranks.get(b.key) ?? -1)
                : 0) ||
              Math.max(b.last?.at ?? 0, drafts[b.key]?.at ?? 0) -
                Math.max(a.last?.at ?? 0, drafts[a.key]?.at ?? 0) ||
              (b.last?.id ?? 0) - (a.last?.id ?? 0)
            : Number(!!b.details?.favorite) - Number(!!a.details?.favorite) ||
              Number(b.online) - Number(a.online) ||
              b.unread - a.unread ||
              collate.compare(displayName(a), displayName(b)),
        ),
    [candidates, presence, recent, drafts, ranks],
  );
  const pinsInView = useMemo(
    () =>
      recent && !term && filter === "全部"
        ? found.filter((p) => p.details?.pinned).map((p) => p.key)
        : [],
    [recent, term, filter, found],
  );
  const pinProps = usePinnedRows(pinsInView);
  function row(p: Contact) {
    return (
      <button
        key={p.key}
        className="person"
        {...pinProps(p.key)}
        data-selected={selected === p.key}
        onClick={() => onSelect(p.key)}
      >
        <span
          className="avatar"
          data-tone={p.seat ? "group" : avatarTone(displayName(p))}
        >
          {p.seat ? (
            <UsersRound className="size-5" />
          ) : p.discovery_only && p.nick === p.addr.split(":")[0] ? (
            <Monitor className="size-5" />
          ) : (
            Array.from(displayName(p))[0]
          )}
          <i
            data-presence={
              p.online && p.native_profile ? p.native_info?.status : undefined
            }
            data-active={p.online && canText(p)}
            data-pending={!canText(p) && p.online}
            aria-label={
              p.online
                ? p.discovery_only || p.native_chat
                  ? discoveryLabel(p)
                  : "在线"
                : "离线"
            }
          />
        </span>
        <span className="min-w-0 flex-1">
          <span className="person-heading">
            <strong className="truncate">{displayName(p)}</strong>
            {!recent &&
              nativeStatus(p) &&
              p.native_info?.status !== "available" && (
                <span
                  className="native-presence"
                  data-presence={p.native_info?.status}
                >
                  {nativeStatus(p)}
                </span>
              )}
            {muted.has(p.key) && (
              <BellOff
                className="size-3.5 shrink-0 text-muted-foreground"
                aria-label="消息免打扰"
              />
            )}
            {recent && p.details?.pinned && (
              <Pin className="pin-icon" aria-label="已置顶" />
            )}
            {!recent && p.details?.favorite && (
              <Star className="star-icon" aria-label="已收藏" />
            )}
            {grouped && !p.online && !!p.lastSeen && (
              <time
                className="seen-at"
                title={
                  "最近在线 · " + new Date(p.lastSeen).toLocaleString("zh-CN")
                }
              >
                {stamp(p.lastSeen)}
              </time>
            )}
            {recent && (p.last || drafts[p.key]) && (
              <time>
                {stamp(Math.max(drafts[p.key]?.at ?? 0, p.last?.at ?? 0))}
              </time>
            )}
          </span>
          <small className="truncate">
            {(pending || reasons.get(p.key) === "待发送") &&
              reasons.has(p.key) && (
                <b className="text-primary">[{reasons.get(p.key)}] </b>
              )}
            {pending && p.seat?.state === "invited" && (
              <b className="text-primary">[群邀请] </b>
            )}
            {!!p.unread && p.mentioned && (
              <b className="text-primary">[有人 @ 我] </b>
            )}
            {rooms && p.seat ? (
              <>
                {p.seat.native ? "内网通 · " : ""}
                {joined(p.seat).length} 人 · {groupStatus(p.seat)}
                {p.seat.room.owner === p.seat.me ? " · 我创建" : ""}
              </>
            ) : recent && drafts[p.key] ? (
              <>
                <b className="text-primary">[草稿] </b>
                {drafts[p.key].text ||
                  (drafts[p.key].parts || drafts[p.key].missing
                    ? "待发送附件"
                    : "引用回复")}
              </>
            ) : recent && p.last ? (
              (!p.last.transfer && p.last.status === "timeout"
                ? "[未确认] "
                : p.last.status
                  ? "我："
                  : p.last.details
                    ? p.last.details.author.nick + "："
                    : "") + p.last.text
            ) : (
              (p.online
                ? p.discovery_only || p.native_chat
                  ? discoveryLabel(p)
                  : p.client
                : "离线") +
              " · " +
              p.addr.split(":")[0]
            )}
          </small>
        </span>
        {p.unread > 0 && (
          <b className="unread">{p.unread > 99 ? "99+" : p.unread}</b>
        )}
      </button>
    );
  }
  return (
    <aside data-open={open} data-list={tab}>
      <header>
        <h2>{rooms ? "群聊" : recent ? "会话" : "联系人"}</h2>
        {rooms ? (
          <GroupButtons open={onSelect} />
        ) : recent ? (
          <div className="flex gap-1">
            <Button
              size="icon"
              variant="outline"
              title="全部标为已读"
              aria-label="全部标为已读"
              disabled={!entries.some((t) => t.last && t.unread)}
              onClick={async () => {
                const snapshot = Object.values(peers).filter(
                  (t) => t.unread && t.last,
                );
                for (const t of snapshot)
                  await useSession.getState().read(t.key, t.last!.id);
              }}
            >
              <CheckCheck />
            </Button>
          </div>
        ) : (
          <div className="flex gap-2">
            <Button
              variant="outline"
              size="icon"
              aria-label="添加联系人"
              title="通过 IP 添加联系人"
              onClick={onAdd}
            >
              <UserRoundPlus />
            </Button>
            <Button
              variant="outline"
              size="icon"
              aria-label="刷新联系人"
              title={mode ? "刷新联系人" : "开始发现"}
              disabled={busy}
              onClick={refresh}
            >
              <RefreshCw className={busy ? "animate-spin" : ""} />
            </Button>
          </div>
        )}
      </header>
      <label className="searchbox">
        <Search />
        <Input
          type="search"
          value={query}
          onChange={(e) => setQuery(e.target.value)}
          placeholder={
            rooms ? "搜索群聊、拼音或首字母" : "姓名、拼音、设备或部门"
          }
          title="支持拼音、首字母、设备名、部门、IP，空格组合多个条件"
          aria-label={hint}
        />
      </label>
      {recent && (
        <div
          role="group"
          className="presence-filter conversation-filter"
          aria-label="筛选会话"
        >
          {filters.map(([label, aria]) => (
            <button
              key={label}
              aria-label={aria}
              aria-pressed={filter === label}
              title={
                label === "待处理"
                  ? "草稿、待办、提醒、待发送消息、群邀请和待处理传输"
                  : aria
              }
              onClick={() => setFilter(label === filter ? "全部" : label)}
            >
              {label}
            </button>
          ))}
        </div>
      )}
      {warning && (
        <p className="pending-warning" role="alert">
          部分待发送记录暂时不可用
        </p>
      )}
      {!recent &&
        !rooms &&
        (groups.length > 0 ||
          favorite ||
          Object.values(peers).some((p) => p.details?.favorite)) && (
          <div className="category-filter">
            <Select
              aria-label="按分组筛选"
              value={selectedGroup}
              onChange={(e) => setCategory(e.target.value)}
            >
              <option value="">全部分组</option>
              {groups.map((name) => (
                <option key={name} value={name}>
                  {name}
                </option>
              ))}
            </Select>
            <Button
              size="icon"
              variant="outline"
              aria-pressed={favorite}
              aria-label="只看收藏"
              title="只看收藏"
              onClick={() => setFavorite((v) => !v)}
            >
              <Star />
            </Button>
          </div>
        )}
      {grouped && (
        <div
          className="presence-filter"
          role="group"
          aria-label="按在线状态筛选"
        >
          {(["全部", "在线", "离线"] as const).map((label, i) => (
            <button
              key={label}
              aria-pressed={presence === label}
              onClick={() => setPresence(label)}
            >
              {label}
              <span>
                {[candidates.length, active, candidates.length - active][i]}
              </span>
            </button>
          ))}
        </div>
      )}
      <section
        ref={setViewport}
        aria-label={rooms ? "群聊列表" : recent ? "最近会话" : "联系人列表"}
      >
        {!found.length && !missing.length ? (
          <Empty>
            {rooms
              ? query
                ? "未找到群聊"
                : "在右上角创建群聊或群发消息"
              : query
                ? recent
                  ? "未找到会话"
                  : "未找到联系人"
                : recent
                  ? filter === "未读"
                    ? "没有未读消息"
                    : filter === "@ 我"
                      ? "暂无未读的提及"
                      : filter === "待处理"
                        ? "暂无待处理会话"
                        : "暂无会话"
                  : favorite || selectedGroup || presence !== "全部"
                    ? "没有符合条件的联系人"
                    : "暂无联系人，可刷新或手动添加"}
          </Empty>
        ) : !grouped ? (
          <WindowedRows
            rows={found}
            render={row}
            getKey={contactKey}
            estimate={rowSize}
            viewport={viewport}
          />
        ) : null}
        {grouped && (
          <DepartmentTree
            viewport={viewport}
            people={found}
            searching={!!term || !!selectedGroup}
            row={row}
          />
        )}
        {missing.map((key, index) => (
          <button key={key} className="person" onClick={() => review(key)}>
            <span className="avatar">
              <Clock3 className="size-5" />
            </span>
            <span className="min-w-0 flex-1">
              <strong>
                原联系人不可用{missing.length > 1 && " " + (index + 1)}
              </strong>
              <small className="truncate">查看或取消待发送消息</small>
            </span>
          </button>
        ))}
      </section>
      {missingKey && (
        <Suspense fallback={null}>
          <Outbox missingKey={missingKey} close={() => review(undefined)} />
        </Suspense>
      )}
      <Separator />
      <button className="person profile" onClick={onSettings} title="连接设置">
        <span className="identity min-w-0">
          <strong className="truncate" title={customNick ?? deviceNick}>
            {customNick ?? deviceNick}
          </strong>
          <small>
            <i data-active={!!mode && !waiting} />
            {waiting
              ? "等待重连"
              : mode === "local"
                ? "本机测试"
                : mode === "lan"
                  ? "在线"
                  : "未连接"}
          </small>
        </span>
      </button>
    </aside>
  );
}
