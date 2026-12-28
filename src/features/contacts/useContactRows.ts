import { useMemo } from "react";
import { useAppearance } from "@/stores/appearance";
import { displayName } from "@/stores/session";
import type { Draft } from "@/stores/drafts";
import type { Contact } from "@/types/session";
import { useContactSearch } from "@/lib/contactSearch";
import {
  belongsToGroup,
  categories,
  directoryContacts,
} from "@/lib/contactDirectory";
import type { ListFilters } from "./listFilters";

const collate = new Intl.Collator("zh-CN", { numeric: true });
function byName(a: Contact, b: Contact) {
  return (
    Number(!!b.details?.favorite) - Number(!!a.details?.favorite) ||
    Number(b.online) - Number(a.online) ||
    b.unread - a.unread ||
    collate.compare(displayName(a), displayName(b))
  );
}

/** The rows one list tab shows, after its filters and the search term. */
export function useContactRows({
  peers,
  tab,
  term,
  filters: { filter, favorite, presence, category },
  drafts,
  reasons,
}: {
  peers: Record<string, Contact>;
  tab: string;
  term: string;
  filters: ListFilters;
  drafts: Record<string, Draft>;
  reasons: Map<string, string>;
}) {
  const rooms = tab === "rooms";
  const recent = tab === "recent";
  const grouped = !recent && !rooms;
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
  const search = useContactSearch(term, recent);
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
          (p.last || drafts[p.key] || reasons.get(p.key) === "待发送") &&
          (filter !== "未读" || p.unread > 0),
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
  return {
    entries,
    groups,
    showCategory,
    selectedGroup,
    candidates,
    active,
    found,
    pinsInView,
  };
}
