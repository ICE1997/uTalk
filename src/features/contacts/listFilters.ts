import { useState } from "react";

export const filters = [
  ["全部", "全部会话"],
  ["未读", "只看未读"],
] as const;
export type Filter = (typeof filters)[number][0];
export type Presence = "全部" | "在线" | "离线";

/** Filters chosen from the list menu. They persist while the list stays mounted. */
export function useListFilters() {
  const [filter, setFilter] = useState<Filter>("全部");
  const [favorite, setFavorite] = useState(false);
  const [presence, setPresence] = useState<Presence>("全部");
  const [category, setCategory] = useState("");
  return {
    filter,
    setFilter,
    favorite,
    setFavorite,
    presence,
    setPresence,
    category,
    setCategory,
    clear() {
      setFilter("全部");
      setPresence("全部");
      setFavorite(false);
      setCategory("");
    },
  };
}
export type ListFilters = ReturnType<typeof useListFilters>;
