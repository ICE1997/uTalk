import type { Message, Session, Transfer } from "./session";

export function directDocument(m: Message) {
  return !m.details && m.device?.startsWith("nwt:")
    ? m.device.split(":").slice(0, 3).join(":")
    : undefined;
}

export function mergeMessages(older: Message[], latest: Message[]) {
  // Normal delivery is ordered. Reloads and history pagination can overlap
  // live events, in which case the live copy still wins.
  if (
    latest.length === 1 &&
    (!older.length || older[older.length - 1].id < latest[0].id)
  )
    return older.concat(latest);
  const items = new Map(older.map((m) => [m.id, m]));
  for (const row of latest) items.set(row.id, row);
  return [...items.values()].sort((a, b) => a.id - b.id);
}

// A receipt, recall or transfer may refer to a message outside the loaded
// window. Preserve both references unless that particular view changed.
export function updateMessages(
  state: Session,
  key: string,
  update: (message: Message) => Message,
) {
  const { peers, page } = state;
  const contact = peers[key];
  const last = contact.last && update(contact.last);
  let messages = page.messages;
  if (key === state.selected) {
    for (let i = 0; i < messages.length; i++) {
      const old = messages[i];
      const next = old === contact.last && last ? last : update(old);
      if (next === old) continue;
      if (messages === page.messages) messages = messages.slice();
      messages[i] = next;
    }
  }
  return {
    peers:
      last === contact.last ? peers : { ...peers, [key]: { ...contact, last } },
    page: messages === page.messages ? page : { ...page, messages },
  };
}

export function updateTransfer(state: Session, key: string, item: Transfer) {
  let { transfers, progressByMember } = state;
  const index = transfers.findIndex((r) => r.item.uid === item.uid);
  const previous = transfers[index];
  if (previous) {
    transfers = transfers.slice();
    transfers[index] = { ...previous, item };
  }
  const member = item.outgoing && key.startsWith("room:");
  if (member) progressByMember = { ...progressByMember, [item.uid]: item };

  // The file card reads live bytes and speed from transfers. Keep history
  // snapshots for actions and grouping up to date on state transitions.
  const prior =
    previous?.item ?? (member ? state.progressByMember[item.uid] : undefined);
  if (
    prior?.stage === "transferring" &&
    item.stage === "transferring" &&
    prior.paused === item.paused &&
    prior.path === item.path &&
    prior.interrupted === item.interrupted &&
    prior.image_acknowledged === item.image_acknowledged
  )
    return { transfers, progressByMember };

  const { peers, page } = updateMessages(state, key, (m) =>
    m.transfer?.uid === item.uid ? { ...m, transfer: item } : m,
  );
  if (peers === state.peers && page === state.page && !member && !previous)
    return state;
  return { transfers, progressByMember, peers, page };
}
