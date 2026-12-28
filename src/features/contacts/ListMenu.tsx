import { memo, type RefObject } from "react";
import { useShallow } from "zustand/react/shallow";
import {
  Check,
  CheckCheck,
  Mail,
  Megaphone,
  RefreshCw,
  UserRoundPlus,
} from "lucide-react";
import { Select } from "@/components/ui/select";
import { markUnread } from "@/lib/markUnread";
import { useSession } from "@/stores/session";
import type { Contact } from "@/types/session";
import { filters, type ListFilters } from "./listFilters";
import type { MenuAnchor } from "./useListMenu";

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

/** Right-click menu of the list: a row's actions, or the tab's filters and tools. */
export function ListMenu({
  menu,
  menuRef,
  close,
  tab,
  filters: f,
  entries,
  candidates,
  active,
  groups,
  selectedGroup,
  showCategory,
  onAdd,
  onRoomAction,
}: {
  menu: MenuAnchor;
  menuRef: RefObject<HTMLDivElement | null>;
  close: () => void;
  tab: string;
  filters: ListFilters;
  entries: Contact[];
  candidates: Contact[];
  active: number;
  groups: string[];
  selectedGroup: string;
  showCategory: boolean;
  onAdd: () => void;
  onRoomAction: (action: "batch" | "create") => void;
}) {
  const { mode, busy, peers, refresh } = useSession(
    useShallow((s) => ({
      mode: s.mode,
      busy: s.busy,
      peers: s.peers,
      refresh: s.refresh,
    })),
  );
  const pick = (run: () => unknown) => () => {
    close();
    void run();
  };
  return (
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
        if (!e.currentTarget.contains(next)) close();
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
      ) : tab === "rooms" ? (
        <>
          <button onClick={pick(() => onRoomAction("create"))}>
            <UserRoundPlus />
            创建群聊
          </button>
          <button onClick={pick(() => onRoomAction("batch"))}>
            <Megaphone />
            群发消息
          </button>
        </>
      ) : tab === "recent" ? (
        <>
          <div role="group" aria-label="筛选会话">
            {filters.map(([label, aria]) => (
              <button
                key={label}
                aria-label={aria}
                aria-pressed={f.filter === label}
                onClick={pick(() => f.setFilter(label))}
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
                aria-pressed={f.presence === label}
                onClick={pick(() => f.setPresence(label))}
              >
                <Check aria-hidden />
                {label}
                <span>
                  {[candidates.length, active, candidates.length - active][i]}
                </span>
              </button>
            ))}
          </div>
          <button
            aria-pressed={f.favorite}
            aria-label="只看收藏"
            onClick={pick(() => f.setFavorite((v) => !v))}
          >
            <Check aria-hidden />
            只看收藏
          </button>
          {showCategory && (
            <CategorySelect
              groups={groups}
              value={selectedGroup}
              onChange={(v) => {
                f.setCategory(v);
                close();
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
  );
}
