import type { Relocated } from "@/types/generated";
import type { Contact } from "@/types/session";
import { useAppearance } from "../appearance";
import { relocateDraft } from "../drafts";
import type { SessionAccess } from "./access";

/**
 * Apply a committed native merge to the window: draft, pin, peer, unread,
 * mute, transfers and selection follow the old thread to the new key. The
 * backend announces every merge; a second call for the same merge does nothing.
 */
export function relocate(access: SessionAccess, r: Relocated) {
  const { peers } = access.get();
  const source = peers[r.from];
  if (!source) return;
  const [, ip, port] = r.to.split(":");
  const dest: Contact = peers[r.to] ?? {
    ...source,
    key: r.to,
    addr: ip + ":" + port,
    online: false,
  };
  relocateDraft(r.from, dest);
  const { pins, reorder } = useAppearance.getState();
  if (pins.includes(r.from))
    reorder([...new Set(pins.map((k) => (k === r.from ? r.to : k)))]);
  access.set((s) => {
    const peers = { ...s.peers };
    const next = peers[r.to] ?? dest;
    delete peers[r.from];
    peers[r.to] = {
      ...next,
      details: r.profile ?? undefined,
      last:
        (source.last?.id ?? 0) > (next.last?.id ?? 0) ? source.last : next.last,
      hidden: false,
      unread: Math.max(next.unread, r.unread),
      first_unread: r.first_unread ?? next.first_unread,
    };
    const muted = s.muted.filter((k) => k !== r.from && k !== r.to);
    if (r.muted) muted.push(r.to);
    return {
      peers,
      muted,
      transfers: s.transfers.map((t) =>
        t.key === r.from ? { ...t, key: r.to } : t,
      ),
    };
  });
  const view = access.view.get();
  if (view.selected === r.from) view.select(r.to);
  else if (view.selected === r.to) void view.load("");
}
