import type { Contact, Mode, NetworkPrefs } from "./session";

export type Member = { id: string; nick: string; joined: boolean };
export type Room = {
  id: string;
  version: number;
  owner: string;
  name: string;
  members: Member[];
  announcement: string;
};
export type Seat = {
  native?: { synced: boolean; confirmed: boolean };
  me: string;
  room: Room;
  state: "active" | "invited" | "left" | "removed" | "closed";
};
export type Delivery = {
  individual?: boolean;
  summary?: {
    reason?: string;
    done: number;
    resumed: number;
    elapsed_ms: number;
    repeated: boolean;
  };
  member: Member;
  uid?: string;
  status: string;
};
export type PostDetails = {
  document?: string;
  id: string;
  author: Member;
  mentions: string[];
  reply?: { author: string; name: string; id: string; excerpt: string };
  deliveries: Delivery[];
};
export const states = {
  active: "已加入",
  invited: "待接受邀请",
  left: "已退出",
  removed: "已移出或解散",
  closed: "已解散",
};
export const bot = "00000000000000000000000000000001";
export const localRoom = (s: Seat) =>
  !s.native && s.room.members.some((m) => m.id === bot);
export const connected = (s: Seat, mode: Mode | null, prefs?: NetworkPrefs) =>
  s.native
    ? mode === "lan" && prefs?.nwt !== false
    : !!mode &&
      localRoom(s) === (mode === "local") &&
      !(mode === "lan" && prefs?.nativeOnly);
export const waitingForOwner = (s: Seat) =>
  !!s.native && s.state === "active" && !s.native.synced;

// Direct Classic offers cannot go to a uTalk ID, even when its group
// channel has disconnected. The engine checks the same rule on dispatch.
export function utalkNodes(peers: Record<string, Contact>) {
  const ids = new Set<string>();
  for (const p of Object.values(peers)) if (p.node) ids.add(p.node);
  return ids;
}

// The native group handshake shares the installation ID with a uTalk peer.
// It never switches their direct chat or direct file transport to Classic.
export function classicMemberId(p: Contact) {
  if (!p.online || p.changed || !p.native_info?.groups) return;
  if (p.client === "内网通" && p.native_chat && !p.fingerprint)
    return p.nwt_uid ?? undefined;
  if (
    p.client === "IPMsg" &&
    p.fingerprint &&
    !p.discovery_only &&
    !p.native_chat &&
    !p.nwt_uid
  )
    return p.node ?? undefined;
}
export const groupType = (s: Seat) => (s.native ? "内网通原生群" : "uTalk 群");
export const groupStatus = (s: Seat) =>
  waitingForOwner(s) ? "等待群主同步" : states[s.state];
export const target = (s?: Seat) =>
  s ? { id: s.room.id, version: s.room.version } : undefined;
export const mention = (s: Seat, m: Member) =>
  "@" +
  m.nick +
  (s.room.members.filter((o) => o.nick === m.nick).length > 1
    ? "·" + m.id.slice(-5)
    : "");
export function mentionsFor(seat: Seat, text: string) {
  if (seat.native) text = text.replace(/^「[^\r\n]*：[^\r\n]*」\r?\n/u, "");
  const boundary = (ch?: string) =>
    !ch || /[\s，。！？、,!?：:；;（）()]/u.test(ch);
  const matches = (name: string) => {
    for (
      let i = text.indexOf(name);
      i >= 0;
      i = text.indexOf(name, i + name.length)
    ) {
      if (boundary(text[i - 1]) && boundary(text[i + name.length])) return true;
    }
    return false;
  };
  return joined(seat)
    .filter((m) => m.id !== seat.me && m.nick && matches(mention(seat, m)))
    .map((m) => m.id);
}
export const joined = (s: Seat) => s.room.members.filter((m) => m.joined);
export function asRoom(
  seat: Seat,
  mode: Mode | null,
  prior?: Contact,
  prefs?: NetworkPrefs,
): Contact {
  const { room } = seat;
  return {
    ...prior,
    seat,
    key: "room:" + room.id,
    addr: "0.0.0.0:0",
    nick: room.name,
    user: room.id,
    host: "room",
    group: groupType(seat),
    client: "IPMsg",
    charset: "Utf8",
    clipboard: true,
    replies: true,
    unread: prior?.unread ?? 0,
    online:
      seat.state === "active" &&
      connected(seat, mode, prefs) &&
      !waitingForOwner(seat),
  };
}
export function refreshRooms(
  peers: Record<string, Contact>,
  mode: Mode | null,
  prefs?: NetworkPrefs,
  reconnect = false,
) {
  return Object.fromEntries(
    Object.entries(peers).map(([key, p]) => [
      key,
      p.seat
        ? asRoom(
            reconnect && p.seat.native && p.seat.me !== p.seat.room.owner
              ? { ...p.seat, native: { ...p.seat.native, synced: false } }
              : p.seat,
            mode,
            p,
            prefs,
          )
        : p,
    ]),
  );
}
