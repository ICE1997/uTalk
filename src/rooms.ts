import type { Contact, Mode } from "./session";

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
  me: string;
  room: Room;
  state: "active" | "invited" | "left" | "removed" | "closed";
};
export type Delivery = { member: Member; uid?: string; status: string };
export type PostDetails = {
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
export const localRoom = (s: Seat) => s.room.members.some((m) => m.id === bot);
export const connected = (s: Seat, mode: Mode | null) =>
  !!mode && localRoom(s) === (mode === "local");
export const target = (s?: Seat) =>
  s ? { id: s.room.id, version: s.room.version } : undefined;
export const mention = (s: Seat, m: Member) =>
  "@" +
  m.nick +
  (s.room.members.filter((o) => o.nick === m.nick).length > 1
    ? "·" + m.id.slice(-5)
    : "");
export const joined = (s: Seat) => s.room.members.filter((m) => m.joined);
export function asRoom(
  seat: Seat,
  mode: Mode | null,
  prior?: Contact,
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
    group: "群聊",
    client: "IPMsg",
    charset: "Utf8",
    clipboard: true,
    replies: true,
    unread: prior?.unread ?? 0,
    online: seat.state === "active" && connected(seat, mode),
  };
}
export function refreshRooms(
  peers: Record<string, Contact>,
  mode: Mode | null,
) {
  return Object.fromEntries(
    Object.entries(peers).map(([key, p]) => [
      key,
      p.seat ? asRoom(p.seat, mode, p) : p,
    ]),
  );
}
