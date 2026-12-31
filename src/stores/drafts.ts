export type { Choice } from "@/types/transfers";
import type { Choice } from "@/types/transfers";
import { create } from "zustand";
import type { Contact, Peer } from "@/types/session";

export type Media =
  Choice | { kind: "image"; name: string; url: string; size: number };
export type Block = Media | { kind: "text"; text: string };
export function blocksOf(draft?: Draft): Block[] {
  return (
    draft?.parts ?? (draft?.text ? [{ kind: "text", text: draft.text }] : [])
  );
}
export function plain(parts: Block[]) {
  return parts.flatMap((p) => (p.kind === "text" ? [p.text] : [])).join("\n");
}
export type Draft = {
  // Only the text projection lives in localStorage. Selection credentials and
  // clipboard pixels are tied to the running application.
  parts?: Block[];
  missing?: number;
  peer: Peer;
  hidden?: boolean;
  text: string;
  reply?: {
    image?: string;
    name?: string;
    id: number;
    mine: boolean;
    excerpt: string;
  };
  at: number;
};
const prefix = "utalk.draft.";
/** 密聊 conversations: their drafts stay in memory, never in localStorage. */
const secret = new Set<string>();
export function secretDraft(key: string, on: boolean) {
  if (!on) return void secret.delete(key);
  secret.add(key);
  try {
    localStorage.removeItem(prefix + key);
  } catch {
    /* Nothing was written either. */
  }
}
/** Drop a conversation's draft, e.g. 密聊 text when the thread is left. */
export function discardDraft(key: string) {
  useDrafts.setState((s) => {
    const { [key]: _, ...entries } = s.entries;
    return { entries };
  });
  try {
    localStorage.removeItem(prefix + key);
  } catch {
    /* Nothing to remove. */
  }
}
/** Whether a notification may switch away from `selected`: never over a
 * draft being written or an open dialog. */
export function mayLeave(selected: string) {
  return (
    !document.querySelector('[role="dialog"]') &&
    !useDrafts.getState().entries[selected]
  );
}
function restore() {
  const drafts: Record<string, Draft> = {};
  for (const name of Object.keys(localStorage)) {
    if (!name.startsWith(prefix)) continue;
    try {
      const data = JSON.parse(localStorage.getItem(name) ?? "null");
      if (data?.peer?.addr && typeof data.text === "string")
        drafts[name.slice(prefix.length)] = { ...data, parts: undefined };
    } catch {
      /* Ignore a damaged draft without losing other conversations. */
    }
  }
  return drafts;
}

export const useDrafts = create<{
  entries: Record<string, Draft>;
  /** Bumped when a merge rewrites a thread's draft, to reload its editor. */
  moved: Record<string, number>;
  error: string;
  update: (
    p: Contact,
    text: string,
    reply?: Draft["reply"],
    parts?: Block[],
  ) => void;
}>((set) => ({
  entries: restore(),
  moved: {},
  error: "",
  update: (p, text, reply, parts) =>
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
      const count = parts?.filter((part) => part.kind !== "text").length ?? 0;
      const entry: Draft = {
        hidden: !p.last && !!p.hidden,
        peer: {
          addr,
          nwt_uid: p.nwt_uid,
          nwt_thread: p.nwt_thread,
          discovery_only: p.discovery_only,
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
      if (text || reply || count)
        entries[key] = count ? { ...entry, parts } : entry;
      else delete entries[key];
      try {
        if (entries[key] && !secret.has(key))
          localStorage.setItem(
            prefix + key,
            JSON.stringify({ ...entry, missing: count || undefined }),
          );
        else localStorage.removeItem(prefix + key);
        return { entries, error: "" };
      } catch {
        return {
          entries,
          error: "无法写入本地存储，草稿重启后丢失",
        };
      }
    }),
}));

const media = (d: Draft) =>
  d.parts?.filter((p) => p.kind !== "text").length ?? d.missing ?? 0;

// Only after the SQLite transaction succeeds. Preserve the live selections
// in memory. As for normal draft edits, persist only text and missing counts.
// If both threads have drafts, the new one comes first and the old one is
// appended after a line break, reply kept from the new one when it has one.
export function relocateDraft(from: string, to: Contact) {
  const { entries, moved: revisions } = useDrafts.getState();
  const old = entries[from];
  if (!old) return;
  const current = entries[to.key];
  const both = current && {
    text: [current.text, old.text].filter(Boolean).join("\n"),
    parts:
      current.parts || old.parts
        ? [...blocksOf(current), ...blocksOf(old)]
        : undefined,
    reply: current.reply ?? old.reply,
    missing: media(current) + media(old) || undefined,
    at: Math.max(current.at, old.at),
  };
  const moved: Draft = {
    ...old,
    ...both,
    peer: {
      ...old.peer,
      addr: to.addr,
      nick: to.nick,
      group: to.group,
      nwt_uid: to.nwt_uid,
      nwt_thread: to.nwt_thread,
    },
    hidden: false,
  };
  const next = { ...entries, [to.key]: moved };
  delete next[from];
  const moves = { ...revisions, [to.key]: (revisions[to.key] ?? 0) + 1 };
  try {
    localStorage.setItem(
      prefix + to.key,
      JSON.stringify({
        ...moved,
        parts: undefined,
        missing: media(moved) || undefined,
      }),
    );
    localStorage.removeItem(prefix + from);
    useDrafts.setState({ entries: next, moved: moves, error: "" });
  } catch {
    useDrafts.setState({
      entries: next,
      moved: moves,
      error: "草稿未写入本地存储，退出前检查存储空间",
    });
  }
}
