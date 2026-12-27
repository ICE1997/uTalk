import type { Session } from "@/types/session";

type Directory = Pick<Session, "peers">;
type Badges = { unread: number; invited: boolean };

// One immutable directory snapshot feeds both badges. Ignore updates that
// change neither visible value, including counts that stay above 99.
const cache = new WeakMap<Directory["peers"], Badges>();

function badges({ peers }: Directory): Badges {
  const cached = cache.get(peers);
  if (cached) return cached;
  let unread = 0;
  let invited = false;
  for (const key in peers) {
    const contact = peers[key];
    unread = Math.min(100, unread + contact.unread);
    invited ||= contact.seat?.state === "invited";
    if (unread === 100 && invited) break;
  }
  const result = { unread, invited };
  cache.set(peers, result);
  return result;
}

export const selectUnread = (state: Directory) => badges(state).unread;
export const selectInvited = (state: Directory) => badges(state).invited;
