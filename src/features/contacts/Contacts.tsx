import { Select } from "@/components/ui/select";
import { preloadable } from "@/lib/preload";
import { usePinnedRows } from "@/components/shared/PaneControls";
import { useAppearance } from "@/stores/appearance";
import { ContactSummary } from "./ContactSummary";
import { useDrafts, type Draft } from "@/stores/drafts";
import {
  memo,
  Suspense,
  useDeferredValue,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
} from "react";
import { useShallow } from "zustand/react/shallow";
import { useContactSearch } from "./contactSearch";
import {
  usePendingThreads,
  pendingReason,
} from "@/features/chat/pendingThreads";
import { WindowedRows } from "@/components/shared/WindowedRows";
import { DepartmentTree } from "./DepartmentTree";
import {
  belongsToGroup,
  categories,
  directoryContacts,
} from "./contactDirectory";
import "@/contactList.css";
import {
  Check,
  CheckCheck,
  Clock3,
  Ellipsis,
  Mail,
  Megaphone,
  Plus,
  RefreshCw,
  UserRoundPlus,
  X,
} from "lucide-react";
import { Empty } from "@/components/ui/empty";
import { Input } from "@/components/ui/input";
import { Button } from "@/components/ui/button";
import { mod } from "@/lib/platform";
import { markUnread } from "@/features/chat/markUnread";
import type { ReactNode } from "react";
import type { Contact } from "@/types/session";
import { displayName, useSession } from "@/stores/session";

const RoomForm = preloadable(
  async () => (await import("@/features/groups/RoomForm")).RoomForm,
);
const Outbox = preloadable(
  async () => (await import("@/features/chat/Outbox")).default,
);
const collate = new Intl.Collator("zh-CN", { numeric: true });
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
function byName(a: Contact, b: Contact) {
  return (
    Number(!!b.details?.favorite) - Number(!!a.details?.favorite) ||
    Number(b.online) - Number(a.online) ||
    b.unread - a.unread ||
    collate.compare(displayName(a), displayName(b))
  );
}

const CategorySelect = memo(function CategorySelect({
  groups,
  value,
  onChange,
}: {
  groups: string[];
  value: string;
  onChange: (category: string) => void;
}) {
  return (
    <Select
      aria-label="按分组筛选"
      value={value}
      onChange={(e) => onChange(e.target.value)}
    >
      <option value="">全部分组</option>
      {groups.map((name) => (
        <option key={name} value={name}>
          {name}
        </option>
      ))}
    </Select>
  );
});

export function Contacts({
  open,
  onSelect,
  onProfile,
  onAdd,
  onSearch,
  profile,
  tabs,
  tools,
}: {
  open: boolean;
  onSelect: (key: string) => void;
  /** The contacts tab opens a contact's page rather than the chat. */
  onProfile: (key: string) => void;
  onAdd: () => void;
  /** Opens the global search (⌘K) from the hint in the list filter. */
  onSearch: () => void;
  profile: ReactNode;
  tabs: ReactNode;
  tools: ReactNode;
}) {
  const [query, setQuery] = useState("");
  const [filter, setFilter] = useState<Filter>("全部");
  const [favorite, setFavorite] = useState(false);
  const [presence, setPresence] = useState<"全部" | "在线" | "离线">("全部");
  const [category, setCategory] = useState("");
  const [menu, setMenu] = useState<{
    x: number;
    y: number;
    /** Set when a row was right-clicked: that conversation's actions. */
    key?: string;
  } | null>(null);
  const menuRef = useRef<HTMLDivElement>(null);
  const menuButton = useRef<HTMLButtonElement>(null);
  // Where focus returns when the menu is dismissed with Escape.
  const opener = useRef<HTMLElement | null>(null);
  function openMenu(
    from: HTMLElement,
    at?: { x: number; y: number },
    key?: string,
  ) {
    const box = from.getBoundingClientRect();
    opener.current = from;
    setMenu({ ...(at ?? { x: box.left + 16, y: box.bottom - 8 }), key });
  }
  // Focus moves in once per opening; the list re-renders on every presence
  // or draft change and must not pull focus back or close an open select.
  useLayoutEffect(() => {
    const el = menuRef.current;
    if (!menu || !el) return;
    (el.querySelector<HTMLElement>("button:enabled, select") ?? el).focus();
  }, [menu]);
  useEffect(() => {
    if (!menu) return;
    const outside = (e: PointerEvent) => {
      const target = e.target as Node;
      if (
        !menuRef.current?.contains(target) &&
        !menuButton.current?.contains(target)
      )
        setMenu(null);
    };
    const escape = (e: KeyboardEvent) => {
      if (e.key !== "Escape") return;
      e.preventDefault();
      setMenu(null);
      opener.current?.focus();
    };
    document.addEventListener("pointerdown", outside, true);
    document.addEventListener("keydown", escape);
    return () => {
      document.removeEventListener("pointerdown", outside, true);
      document.removeEventListener("keydown", escape);
    };
  }, [menu]);
  const [roomAction, setRoomAction] = useState<"batch" | "create" | null>(null);
  const { mode, busy, peers, tab, selected, refresh } = useSession(
    useShallow((s) => ({
      mode: s.mode,
      busy: s.busy,
      peers: s.peers,
      tab: s.tab,
      selected: s.selected,
      refresh: s.refresh,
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
  // A search only removes rows. Keep directory collation, pin order and
  // group options independent of the input so each keystroke can reuse them.
  const entries = useMemo(() => {
    if (grouped) return directoryContacts(peers).sort(byName);
    const all = Object.values(peers);
    return rooms ? all.filter((p) => p.seat).sort(byName) : all;
  }, [peers, grouped, rooms]);
  const groups = useMemo(
    () => (grouped ? categories(entries) : []),
    [grouped, entries],
  );
  const showCategory = useMemo(
    () =>
      grouped &&
      (groups.length > 0 ||
        favorite ||
        Object.values(peers).some((p) => p.details?.favorite)),
    [grouped, groups, favorite, peers],
  );
  const selectedGroup = groups.includes(category) ? category : "";
  const hint = rooms ? "搜索群聊" : recent ? "搜索会话" : "搜索联系人或 IP";
  const term = useDeferredValue(query.trim());
  const search = useContactSearch(term, recent);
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
  const pins = useAppearance((s) => s.pins);
  const ranks = useMemo(() => new Map(pins.map((key, i) => [key, i])), [pins]);
  const ordered = useMemo(() => {
    if (!recent) {
      if (!favorite && !selectedGroup) return entries;
      return entries.filter(
        (p) =>
          (!favorite || p.details?.favorite) &&
          (!selectedGroup || belongsToGroup(p, selectedGroup)),
      );
    }
    return entries
      .filter(
        (p) =>
          !p.hidden &&
          (pending
            ? drafts[p.key] || pendingReason(p, reasons)
            : p.last || drafts[p.key] || reasons.get(p.key) === "待发送") &&
          (filter !== "未读" || p.unread > 0) &&
          (filter !== "@ 我" || (p.unread > 0 && p.mentioned)),
      )
      .sort(
        (a, b) =>
          Number(!!b.details?.pinned) - Number(!!a.details?.pinned) ||
          (a.details?.pinned
            ? (ranks.get(a.key) ?? -1) - (ranks.get(b.key) ?? -1)
            : 0) ||
          Math.max(b.last?.at ?? 0, drafts[b.key]?.at ?? 0) -
            Math.max(a.last?.at ?? 0, drafts[a.key]?.at ?? 0) ||
          (b.last?.id ?? 0) - (a.last?.id ?? 0),
      );
  }, [
    entries,
    recent,
    favorite,
    selectedGroup,
    pending,
    drafts,
    reasons,
    filter,
    ranks,
  ]);
  const candidates = useMemo(() => search(ordered), [ordered, search]);
  const active = useMemo(
    () => (grouped ? candidates.reduce((n, p) => n + Number(p.online), 0) : 0),
    [candidates, grouped],
  );
  const found = useMemo(
    () =>
      presence === "全部"
        ? candidates
        : candidates.filter((p) => p.online === (presence === "在线")),
    [candidates, presence],
  );
  const pinsInView = useMemo(
    () =>
      recent && !term && filter === "全部"
        ? found.filter((p) => p.details?.pinned).map((p) => p.key)
        : [],
    [recent, term, filter, found],
  );
  const pinProps = usePinnedRows(pinsInView);
  const today = new Date().toDateString();
  function row(p: Contact) {
    const pin = pinProps(p.key);
    return (
      <button
        key={p.key}
        className="person"
        {...pin}
        data-selected={selected === p.key}
        onContextMenu={(e) => {
          e.preventDefault();
          if (!recent) return;
          // The keyboard menu key reports no pointer position.
          const pointer = e.clientX || e.clientY;
          openMenu(
            e.currentTarget,
            pointer ? { x: e.clientX, y: e.clientY } : undefined,
            p.key,
          );
        }}
        onKeyDown={(e) => {
          if (
            recent &&
            (e.key === "ContextMenu" || (e.shiftKey && e.key === "F10"))
          ) {
            e.preventDefault();
            openMenu(e.currentTarget, undefined, p.key);
          } else pin.onKeyDown?.(e);
        }}
        onClick={(e) => {
          if (tab === "contacts") return onProfile(p.key);
          onSelect(p.key);
          // Mouse clicks move on to the composer; keyboard users stay here.
          if (e.detail > 0)
            requestAnimationFrame(() =>
              dispatchEvent(new Event("utalk:compose")),
            );
        }}
      >
        <ContactSummary
          person={p}
          tab={tab}
          draft={drafts[p.key]}
          pending={pending}
          muted={muted.has(p.key)}
          reason={reasons.get(p.key)}
          today={today}
        />
      </button>
    );
  }
  const pick = (run: () => unknown) => () => {
    setMenu(null);
    void run();
  };
  // Filters live in the tab menu; a chip shows the one in force.
  const activeFilter = recent
    ? filter === "全部"
      ? ""
      : filters.find(([label]) => label === filter)![1]
    : grouped
      ? [
          presence === "全部" ? "" : presence,
          favorite ? "收藏" : "",
          selectedGroup,
        ]
          .filter(Boolean)
          .join(" · ")
      : "";
  function clearFilters() {
    setFilter("全部");
    setPresence("全部");
    setFavorite(false);
    setCategory("");
  }
  return (
    <aside data-open={open} data-list={tab} data-tauri-drag-region>
      {profile}
      <div className="side-search">
        <label className="searchbox">
          <Input
            type="search"
            value={query}
            onChange={(e) => setQuery(e.target.value)}
            placeholder="搜索"
            aria-label={hint}
          />
          <button
            type="button"
            className="search-key"
            aria-label="全局搜索"
            title="全局搜索"
            onClick={onSearch}
          >
            {mod}K
          </button>
        </label>
        <Button
          ref={menuButton}
          variant="ghost"
          size="icon"
          aria-label="列表选项"
          title="更多"
          aria-haspopup="true"
          aria-expanded={!!menu && !menu.key}
          onClick={(e) => {
            if (menu && !menu.key) setMenu(null);
            else {
              // Below the button, right-aligned with the sidebar edge.
              const box = e.currentTarget.getBoundingClientRect();
              openMenu(e.currentTarget, {
                x: box.right - 212,
                y: box.bottom + 4,
              });
            }
          }}
        >
          <Ellipsis />
        </Button>
      </div>
      {/* Right-click the tabs for this list's filters and actions. */}
      <div
        className="side-tabs-wrap"
        onContextMenu={(e) => {
          e.preventDefault();
          openMenu(e.currentTarget, { x: e.clientX, y: e.clientY });
        }}
      >
        {tabs}
      </div>
      {menu && (
        <div
          className="list-menu"
          role="group"
          aria-label="列表选项"
          style={{
            left: Math.max(8, Math.min(menu.x, innerWidth - 248)),
            top: Math.max(8, Math.min(menu.y, innerHeight - 320)),
          }}
          ref={menuRef}
          tabIndex={-1}
          onBlur={(e) => {
            const next = e.relatedTarget;
            if (
              !e.currentTarget.contains(next) &&
              !menuButton.current?.contains(next)
            )
              setMenu(null);
          }}
          // WebKit does not focus a clicked button; keep focus inside.
          onMouseDown={(e) => {
            if (!(e.target instanceof HTMLSelectElement)) e.preventDefault();
          }}
        >
          {menu.key ? (
            <button
              disabled={!peers[menu.key]?.last}
              onClick={pick(() =>
                markUnread(menu.key!).catch((e) =>
                  useSession.setState({ error: String(e) }),
                ),
              )}
            >
              <Mail />
              标记未读
            </button>
          ) : rooms ? (
            <>
              <button onClick={pick(() => setRoomAction("create"))}>
                <UserRoundPlus />
                创建群聊
              </button>
              <button onClick={pick(() => setRoomAction("batch"))}>
                <Megaphone />
                群发消息
              </button>
            </>
          ) : recent ? (
            <>
              <div role="group" aria-label="筛选会话">
                {filters.map(([label, aria]) => (
                  <button
                    key={label}
                    aria-label={aria}
                    aria-pressed={filter === label}
                    onClick={pick(() => setFilter(label))}
                  >
                    <Check aria-hidden />
                    {aria}
                  </button>
                ))}
              </div>
              <hr />
              <button
                disabled={!entries.some((t) => t.last && t.unread)}
                onClick={pick(async () => {
                  const snapshot = Object.values(peers).filter(
                    (t) => t.unread && t.last,
                  );
                  for (const t of snapshot)
                    await useSession.getState().read(t.key, t.last!.id);
                })}
              >
                <CheckCheck />
                全部标为已读
              </button>
            </>
          ) : (
            <>
              <div role="group" aria-label="按在线状态筛选">
                {(["全部", "在线", "离线"] as const).map((label, i) => (
                  <button
                    key={label}
                    aria-pressed={presence === label}
                    onClick={pick(() => setPresence(label))}
                  >
                    <Check aria-hidden />
                    {label}
                    <span>
                      {
                        [candidates.length, active, candidates.length - active][
                          i
                        ]
                      }
                    </span>
                  </button>
                ))}
              </div>
              <button
                aria-pressed={favorite}
                aria-label="只看收藏"
                onClick={pick(() => setFavorite((v) => !v))}
              >
                <Check aria-hidden />
                只看收藏
              </button>
              {showCategory && (
                <CategorySelect
                  groups={groups}
                  value={selectedGroup}
                  onChange={(v) => {
                    setCategory(v);
                    setMenu(null);
                  }}
                />
              )}
              <hr />
              <button aria-label="添加联系人" onClick={pick(onAdd)}>
                <UserRoundPlus />
                通过 IP 添加
              </button>
              <button
                aria-label="刷新联系人"
                disabled={busy}
                onClick={pick(refresh)}
              >
                <RefreshCw />
                {mode ? "刷新联系人" : "开始发现"}
              </button>
            </>
          )}
        </div>
      )}
      {roomAction && (
        <Suspense fallback={null}>
          <RoomForm
            batch={roomAction === "batch"}
            close={() => setRoomAction(null)}
            open={onSelect}
          />
        </Suspense>
      )}
      {rooms && (
        <button
          className="new-room"
          aria-label="创建群聊"
          onClick={() => setRoomAction("create")}
        >
          <Plus aria-hidden />
          新建群聊
        </button>
      )}
      {activeFilter && (
        <div className="filter-chip">
          <span>{activeFilter}</span>
          <button aria-label="清除筛选" onClick={clearFilters}>
            <X />
          </button>
        </div>
      )}
      {warning && (
        <p className="pending-warning" role="alert">
          部分待发送记录暂时不可用
        </p>
      )}
      <section
        ref={setViewport}
        aria-label={rooms ? "群聊列表" : recent ? "最近会话" : "联系人列表"}
      >
        {!found.length && !missing.length ? (
          rooms && !query ? null : (
            <Empty>
              {rooms
                ? query
                  ? "未找到群聊"
                  : ""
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
          )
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
      {tools}
    </aside>
  );
}
