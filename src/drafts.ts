import { create } from "zustand";
import type { Contact, Peer } from "./session";

export type Draft = {
  peer: Peer;
  hidden?: boolean;
  text: string;
  reply?: { name?: string; id: number; mine: boolean; excerpt: string };
  at: number;
};
const prefix = "utalk.draft.";
function restore() {
  const drafts: Record<string, Draft> = {};
  for (const name of Object.keys(localStorage)) {
    if (!name.startsWith(prefix)) continue;
    try {
      const data = JSON.parse(localStorage.getItem(name) ?? "null");
      if (data?.peer?.addr && typeof data.text === "string")
        drafts[name.slice(prefix.length)] = data;
    } catch {
      /* Ignore a damaged draft without losing other conversations. */
    }
  }
  return drafts;
}

export const useDrafts = create<{
  entries: Record<string, Draft>;
  error: string;
  update: (p: Contact, text: string, reply?: Draft["reply"]) => void;
}>((set) => ({
  entries: restore(),
  error: "",
  update: (p, text, reply) =>
    set((s) => {
      const {
        addr,
        nick,
        user,
        host,
        group,
        charset,
        client,
        clipboard,
        replies,
        key,
      } = p;
      const entries = { ...s.entries };
      const entry = {
        hidden: !p.last && !!p.hidden,
        peer: {
          addr,
          nick,
          user,
          host,
          group,
          charset,
          client,
          clipboard,
          replies,
        },
        text,
        reply,
        at: Date.now(),
      };
      if (text || reply) entries[key] = entry;
      else delete entries[key];
      try {
        if (entries[key])
          localStorage.setItem(prefix + key, JSON.stringify(entry));
        else localStorage.removeItem(prefix + key);
        return { entries, error: "" };
      } catch {
        return {
          entries,
          error: "草稿暂时只保留在本次运行中，无法写入本地存储。",
        };
      }
    }),
}));
