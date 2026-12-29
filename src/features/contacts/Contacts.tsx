import { preloadable } from "@/lib/preload";
import { usePinnedRows } from "@/components/shared/PaneControls";
import { ContactSummary } from "./ContactSummary";
import { useDrafts, type Draft } from "@/stores/drafts";
import {
  Suspense,
  useDeferredValue,
  useLayoutEffect,
  useMemo,
  useState,
} from "react";
import { usePendingThreads } from "@/hooks/usePendingThreads";
import { WindowedRows } from "@/components/shared/WindowedRows";
import { DepartmentTree } from "./DepartmentTree";
import { Clock3, Plus, X } from "lucide-react";
import { Empty } from "@/components/ui/empty";
import { Input } from "@/components/ui/input";
import { mod } from "@/lib/platform";
import type { ReactNode } from "react";
import type { Contact } from "@/types/session";
import { requestComposeFocus } from "@/lib/composeIntent";
import { useSession, useView } from "@/stores/session";
import { filters, useListFilters } from "./listFilters";
import { useListMenu } from "./useListMenu";
import { preloadPinyin } from "@/lib/contactSearch";
import { useContactRows } from "./useContactRows";
import { ListMenu } from "./ListMenu";

const RoomForm = preloadable(
  async () => (await import("@/features/groups/RoomForm")).RoomForm,
);
const Outbox = preloadable(
  async () => (await import("@/features/chat/Outbox")).default,
);
const contactKey = (p: Contact) => p.key;
const rowSize = () => 74;
const noDrafts: Record<string, Draft> = {};

export function Contacts({
  open,
  onSelect,
  onAdd,
  onSearch,
  profile,
  tabs,
  tools,
}: {
  open: boolean;
  onSelect: (key: string) => void;
  /** The contacts tab opens a contact's page rather than the chat. */
  onAdd: () => void;
  /** Opens the global search (⌘K) from the hint in the list filter. */
  onSearch: () => void;
  profile: ReactNode;
  tabs: ReactNode;
  tools: ReactNode;
}) {
  const [query, setQuery] = useState("");
  const f = useListFilters();
  const { menu, menuRef, openMenu, closeMenu } = useListMenu();
  const [roomAction, setRoomAction] = useState<"batch" | "create" | null>(null);
  const peers = useSession((s) => s.peers);
  const tab = useView((s) => s.tab);
  const selected = useView((s) => s.selected);
  const rooms = tab === "rooms";
  const recent = tab === "recent";
  const drafts = useDrafts((s) => (recent ? s.entries : noDrafts));
  const mutedKeys = useSession((s) => s.muted);
  const muted = useMemo(() => new Set(mutedKeys), [mutedKeys]);
  const grouped = !recent && !rooms;
  // A virtual list can mount with its parent on a cold start. Pass the
  // attached scroll element as state so the first measurement always runs.
  const [viewport, setViewport] = useState<HTMLElement | null>(null);
  const { reasons, warning } = usePendingThreads(recent);
  const hint = rooms ? "搜索群聊" : recent ? "搜索会话" : "搜索联系人或 IP";
  const term = useDeferredValue(query.trim());
  const {
    entries,
    groups,
    showCategory,
    selectedGroup,
    candidates,
    active,
    found,
    pinsInView,
  } = useContactRows({ peers, tab, term, filters: f, drafts, reasons });
  // A queue with no previous messages or saved contact may be the only
  // reference left after restart. List it after the real conversations.
  const [missingKey, review] = useState<string>();
  const missing = useMemo(
    () =>
      recent && !term && f.filter === "全部"
        ? Array.from(reasons.keys()).filter(
            (key) =>
              reasons.get(key) === "待发送" &&
              !peers[key] &&
              !key.startsWith("room:"),
          )
        : [],
    [recent, term, f.filter, reasons, peers],
  );
  useLayoutEffect(() => {
    if (viewport) viewport.scrollTop = 0;
  }, [viewport, term, f.filter, f.presence, f.favorite, selectedGroup]);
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
          onSelect(p.key);
          // Mouse clicks move on to the composer; keyboard users stay here.
          if (e.detail > 0) requestComposeFocus();
        }}
      >
        <ContactSummary
          person={p}
          tab={tab}
          draft={drafts[p.key]}
          muted={muted.has(p.key)}
          reason={reasons.get(p.key)}
          today={today}
        />
      </button>
    );
  }
  // Filters live in the tab menu; a chip shows the one in force.
  const activeFilter = recent
    ? f.filter === "全部"
      ? ""
      : filters.find(([label]) => label === f.filter)![1]
    : grouped
      ? [
          f.presence === "全部" ? "" : f.presence,
          f.favorite ? "收藏" : "",
          selectedGroup,
        ]
          .filter(Boolean)
          .join(" · ")
      : "";
  return (
    <aside data-open={open} data-list={tab} data-tauri-drag-region>
      {profile}
      <div className="side-search">
        <label className="searchbox">
          <Input
            type="search"
            value={query}
            onChange={(e) => setQuery(e.target.value)}
            onFocus={() => void preloadPinyin()}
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
        <ListMenu
          menu={menu}
          menuRef={menuRef}
          close={closeMenu}
          tab={tab}
          filters={f}
          entries={entries}
          candidates={candidates}
          active={active}
          groups={groups}
          selectedGroup={selectedGroup}
          showCategory={showCategory}
          onAdd={onAdd}
          onRoomAction={setRoomAction}
        />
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
          <button aria-label="清除筛选" onClick={f.clear}>
            <X />
          </button>
        </div>
      )}
      {warning && (
        <p className="pending-warning" role="alert">
          部分待发记录不可用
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
                    ? f.filter === "未读"
                      ? "没有未读消息"
                      : "暂无会话"
                    : f.favorite || selectedGroup || f.presence !== "全部"
                      ? "没有符合条件的联系人"
                      : "暂无联系人"}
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
