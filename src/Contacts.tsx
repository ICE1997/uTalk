import { ListDivider, usePinnedRows } from "./PaneControls";
import { avatarTone, useAppearance } from "./appearance";
import { GroupButtons } from "./RoomActions";
import { groupStatus, joined } from "./rooms";
import { Monitor, UsersRound, CheckCheck } from "lucide-react";
import { useDrafts } from "./drafts";
import { useMemo, useState } from "react";
import { DepartmentTree } from "./DepartmentTree";
import {
  ListFilter,
  BellOff,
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

function stamp(at: number) {
  const d = new Date(at);
  return d.toDateString() === new Date().toDateString()
    ? d.toLocaleTimeString("zh-CN", {
        hour: "2-digit",
        minute: "2-digit",
        hour12: false,
      })
    : d.toLocaleDateString("zh-CN", { month: "numeric", day: "numeric" });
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
  const [unreadOnly, setUnreadOnly] = useState(false);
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
  } = useSession();
  const drafts = useDrafts((s) => s.entries);
  const muted = useSession((s) => s.muted);
  const rooms = tab === "rooms";
  const recent = tab === "recent";
  const grouped = !recent && !rooms;
  const groups = useMemo(
    () => (grouped ? categories(peers) : []),
    [grouped, peers],
  );
  const selectedGroup = groups.includes(category) ? category : "";
  const hint = rooms ? "搜索群聊" : recent ? "搜索会话" : "搜索联系人或 IP";
  const term = query.trim().toLowerCase();
  const candidates = useMemo(
    () =>
      (grouped ? directoryContacts(peers) : Object.values(peers)).filter(
        (p) =>
          (rooms
            ? !!p.seat
            : recent
              ? !p.hidden && (p.last || drafts[p.key])
              : true) &&
          (!favorite || p.details?.favorite) &&
          (!selectedGroup || belongsToGroup(p, selectedGroup)) &&
          (!unreadOnly || p.unread > 0) &&
          (!term ||
            [
              p.nick,
              p.addr,
              p.host,
              p.group,
              p.details?.alias,
              p.details?.category,
              recent ? p.last?.text : "",
            ].some((v) => v?.toLowerCase().includes(term))),
      ),
    [
      grouped,
      peers,
      rooms,
      recent,
      drafts,
      favorite,
      selectedGroup,
      unreadOnly,
      term,
    ],
  );
  const active = candidates.reduce((n, p) => n + Number(p.online), 0);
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
              displayName(a).localeCompare(displayName(b), "zh"),
        ),
    [candidates, presence, recent, drafts, ranks],
  );
  const pinProps = usePinnedRows(
    recent && !term && !unreadOnly
      ? found.filter((p) => p.details?.pinned).map((p) => p.key)
      : [],
  );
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
            {muted.includes(p.key) && (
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
            {recent && (
              <time>
                {stamp(Math.max(drafts[p.key]?.at ?? 0, p.last?.at ?? 0))}
              </time>
            )}
          </span>
          <small className="truncate">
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
      <ListDivider />
      <header>
        <h2>
          {rooms
            ? "群聊"
            : recent
              ? unreadOnly
                ? "未读会话"
                : "会话"
              : "联系人"}
        </h2>
        {rooms ? (
          <GroupButtons open={onSelect} />
        ) : recent ? (
          <div className="flex gap-1">
            <Button
              size="icon"
              variant="outline"
              title="全部标为已读"
              aria-label="全部标为已读"
              disabled={!Object.values(peers).some((t) => t.last && t.unread)}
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
            <Button
              variant={unreadOnly ? "default" : "outline"}
              size="icon"
              aria-label="只看未读"
              title={unreadOnly ? "显示全部会话" : "只看未读"}
              aria-pressed={unreadOnly}
              onClick={() => setUnreadOnly((v) => !v)}
            >
              <ListFilter />
            </Button>
          </div>
        ) : (
          <div className="flex gap-2">
            <Button
              variant="outline"
              size="icon"
              aria-label="添加联系人"
              title="添加 IP 或导入内网通通讯录"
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
          placeholder={hint}
          aria-label={hint}
        />
      </label>
      {!recent &&
        !rooms &&
        (groups.length > 0 ||
          favorite ||
          Object.values(peers).some((p) => p.details?.favorite)) && (
          <div className="category-filter">
            <select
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
            </select>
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
        aria-label={rooms ? "群聊列表" : recent ? "最近会话" : "联系人列表"}
      >
        {!found.length ? (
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
                  ? unreadOnly
                    ? "没有未读消息"
                    : "暂无会话"
                  : favorite || selectedGroup || presence !== "全部"
                    ? "没有符合条件的联系人"
                    : "暂无联系人，可刷新发现或点 + 导入通讯录"}
          </Empty>
        ) : !grouped ? (
          found.map(row)
        ) : null}
        {grouped && (
          <DepartmentTree
            people={found}
            searching={!!term || !!selectedGroup}
            row={row}
          />
        )}
      </section>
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
