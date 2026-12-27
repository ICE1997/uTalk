import { refreshMarks } from "./personal";
import {
  asRoom,
  refreshRooms,
  target,
  mentionsFor,
  type Seat,
  type PostDetails,
} from "./rooms";
import { useDrafts } from "./drafts";
import { create } from "zustand";
import { invoke, isTauri } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";

export type Mode = "local" | "lan";
export type Tab = "recent" | "contacts" | "rooms";
export type NetworkPrefs = {
  nativeOnly?: boolean;
  nwt?: boolean;
  department?: string;
  adapter: string;
  manual: string[];
  broadcast: boolean;
  autoConnect: boolean;
};
export type Adapter = { id: string; name: string; ip: string; prefix: number };
type LinkStatus = {
  bound: string;
  tcp: boolean;
  nwt?: boolean;
  profiles?: boolean;
  waiting: string;
};
export type NetworkInfo = {
  interfaces: Adapter[];
  prefs: NetworkPrefs;
  status: LinkStatus;
  startup: boolean;
};
export type Details = {
  alias: string;
  category: string;
  favorite: boolean;
  pinned: boolean;
};
type Profile = Details & { key: string; peer: Peer };
const nativeStatuses = {
  available: "在线",
  busy: "忙碌",
  meeting: "开会中",
  away: "离开",
} as const;
export type Peer = {
  discovery_only?: boolean;
  nwt_uid?: string | null;
  native_profile?: boolean;
  native_info?: {
    groups?: boolean;
    folder_port?: number | null;
    signature: string;
    status: keyof typeof nativeStatuses | null;
    custom_avatar: boolean;
  };
  native_chat?: boolean;
  native_file_port?: number | null;
  nwt_thread?: boolean;
  fingerprint?: string | null;
  changed?: boolean;
  node?: string | null;
  addr: string;
  nick: string;
  user: string;
  group: string;
  host: string;
  client: "内网通" | "IPMsg";
  charset: "Gbk" | "Utf8";
  clipboard: boolean;
  replies?: boolean;
  folders?: boolean;
};
export function peerInfo({
  discovery_only,
  native_profile,
  native_info,
  native_chat,
  native_file_port,
  nwt_thread,
  nwt_uid,
  fingerprint,
  changed,
  addr,
  nick,
  user,
  group,
  host,
  client,
  charset,
  clipboard,
  replies,
  folders,
  node,
}: Peer): Peer {
  return {
    discovery_only,
    native_profile,
    native_info,
    native_chat,
    native_file_port,
    nwt_thread,
    nwt_uid,
    fingerprint,
    changed,
    addr,
    nick,
    user,
    group,
    host,
    client,
    charset,
    clipboard,
    replies,
    folders,
    node,
  };
}
export type Transfer = {
  rate_kib?: number;
  addr?: string;
  group_share?: {
    ticket?: string | null;
    repeated?: boolean;
    durable?: boolean;
    auto_until?: number;
    room: string;
    member: string;
    post: string;
  };
  classic_document?: string;
  elapsed_ms?: number;
  folder?: boolean;
  uid: string;
  file: { name: string; size: number; image: boolean; modified?: number };
  stage:
    | "queued"
    | "waiting"
    | "transferring"
    | "completed"
    | "rejected"
    | "cancelled"
    | "expired"
    | "failed";
  outgoing: boolean;
  image_acknowledged?: boolean;
  done: number;
  resumed?: number;
  retained?: number;
  bps?: number;
  paused?: boolean;
  interrupted?: boolean;
  items?: number;
  items_done?: number;
  path: string | null;
  detail: string | null;
};
export type TransferRecord = {
  details?: PostDetails;
  id: number;
  key: string;
  item: Transfer;
  at: number;
};
export const inProgress = (item: Transfer) =>
  item.stage === "queued" ||
  item.stage === "waiting" ||
  item.stage === "transferring";
export function groupRecipients(r: TransferRecord) {
  return r.item.outgoing && r.key.startsWith("room:")
    ? (r.details?.deliveries.filter((d) => d.uid) ?? [])
    : [];
}
export function activeRecord(r: TransferRecord) {
  const members = groupRecipients(r);
  return members.length
    ? members.some((d) => d.status === "pending" || d.status === "queued")
    : inProgress(r.item);
}
export function directDocument(m: Message) {
  return !m.details && m.device?.startsWith("nwt:")
    ? m.device.split(":").slice(0, 3).join(":")
    : undefined;
}

export type Message = {
  device?: string | null;
  details?: PostDetails;
  recalled?: boolean;
  starred?: boolean;
  quote?: { target: number | null; mine: boolean; excerpt: string } | null;
  transfer?: Transfer | null;
  id: number;
  packet: string;
  text: string;
  original_text?: string;
  at: number;
  status: null | "pending" | "delivered" | "sent" | "timeout";
};
type Thread = {
  hidden?: boolean;
  key: string;
  peer: Peer;
  last: Message;
  unread: number;
  first_unread?: number | null;
  mentioned?: boolean;
};
export type Contact = Peer & {
  seat?: Seat;
  key: string;
  online: boolean;
  remembered?: boolean;
  lastSeen?: number | null;
  hidden?: boolean;
  unread: number;
  first_unread?: number | null;
  mentioned?: boolean;
  last?: Message;
  details?: Details;
};
export const displayName = (p: Contact) => p.details?.alias || p.nick;

// The address used to key history has a logical IPMsg port even when the
// network transport is exclusively Classic. Do not present it as a live port.
export function displayEndpoint(p: Contact) {
  const ip = p.addr.split(":")[0];
  if (p.native_chat || (p.online && p.discovery_only && p.native_profile))
    return ip + ":9012";
  if (p.discovery_only) return p.online ? ip + ":9011" : ip;
  return p.addr;
}
// discovery_only describes the absence of an IPMsg endpoint. Native text
// is a separate, live capability that never enables files by itself.
export function canText(p: Peer) {
  return !p.discovery_only || !!(p.native_chat && p.nwt_uid);
}
export function canFiles(p: Peer) {
  return !p.discovery_only || !!(p.native_file_port && p.nwt_uid);
}
export function canFolders(p: Contact) {
  if (!p.online || p.changed) return false;
  if (p.seat) return p.seat.state === "active" && !!p.seat.native?.synced;
  return p.fingerprint
    ? !!p.folders
    : !!(p.nwt_uid && p.native_profile && p.native_info?.folder_port);
}
export function nativeStatus(p: Contact) {
  const status = p.native_info?.status;
  return p.online && p.native_profile && status ? nativeStatuses[status] : "";
}
export function discoveryLabel(p: Peer) {
  if (p.native_file_port && p.native_chat) return "原生图文与文件";
  if (p.native_chat) return "原生文字";
  return p.native_profile ? "在线 · 仅名片" : "仅发现";
}
export function department(p: Contact) {
  const value = p.group?.trim();
  if (!value || ["内网通联系人", "内网通", "uTalk", "未分组"].includes(value))
    return "";
  return value
    .split("/")
    .map((s) => s.trim())
    .filter(Boolean)
    .join("/");
}
export const contactGroup = (p: Contact) =>
  p.details?.category.trim() || department(p) || "未分组";
export function belongsToGroup(p: Contact, name: string) {
  const path = department(p);
  return (
    contactGroup(p) === name || path === name || path.startsWith(name + "/")
  );
}
// Keep address-scoped history and local notes intact. A previous address
// with a saved profile must not appear as a second device in the directory.
export function directoryContacts(peers: Record<string, Contact>) {
  const rows = Object.values(peers).filter(
    (p) => !p.seat && (p.online || p.details || p.remembered),
  );
  const devices = new Set(
    rows.filter((p) => p.online || p.remembered).map((p) => p.nwt_uid),
  );
  return rows.filter(
    (p) => p.online || p.remembered || !p.nwt_uid || !devices.has(p.nwt_uid),
  );
}
export function categories(peers: Record<string, Contact>) {
  const result = new Set<string>();
  for (const p of directoryContacts(peers)) {
    if (p.details?.category) result.add(p.details.category);
    const path = department(p);
    if (path) {
      const parts = path.split("/");
      for (let i = 1; i <= Math.min(3, parts.length); i++)
        result.add(parts.slice(0, i).join("/"));
      result.add(path);
    }
  }
  return Array.from(result).sort((a, b) => a.localeCompare(b, "zh"));
}
type Page = { messages: Message[]; more: boolean };
type Notice =
  | { type: "room"; seat: Seat }
  | { type: "revised"; key: string; message: Message }
  | { type: "online"; key: string; peer: Peer }
  | { type: "offline"; key: string; last_seen?: number | null }
  | { type: "warning"; detail: string }
  | { type: "message"; key: string; message: Message }
  | { type: "transfer"; key: string; item: Transfer }
  | { type: "receipt"; key: string; id: number; delivered: boolean };

// A batch can contain several messages in the same thread. Track their
// individual receipts even after another file becomes the latest message.
const observers = new Set<(event: Notice) => void>();
export function watchNotices(cb: (event: Notice) => void) {
  observers.add(cb);
  return () => {
    observers.delete(cb);
  };
}

export type Change =
  | { action: "delete"; ids: number[] }
  | { action: "star"; ids: number[]; value: boolean }
  | { action: "hide" | "clear"; through: number }
  | { action: "mute"; value: boolean };
type Session = {
  anchor: number;
  muted: string[];
  locate: (key: string, id: number) => Promise<void>;
  manage: (key: string, change: Change) => Promise<void>;
  deviceNick: string;
  customNick: string | null;
  mode: Mode | null;
  busy: boolean;
  bound: string;
  waiting: string;
  tcp: boolean;
  nwt?: boolean;
  profiles?: boolean;
  network?: NetworkInfo;
  inspect: () => Promise<void>;
  configure: (prefs: NetworkPrefs) => Promise<void>;
  edit: (key: string, details: Details) => Promise<void>;
  error: string;
  selected: string;
  unreadJump: number;
  tab: Tab;
  peers: Record<string, Contact>;
  progressByMember: Record<string, Transfer>;
  transfers: TransferRecord[];
  lastRecall?: number;
  directory: string;
  setDirectory: (action?: "choose" | "reset") => Promise<void>;
  log: string[];
  page: Page;
  loading: boolean;
  query: string;
  save: (nick: string | null) => void;
  select: (key: string) => void;
  load: (query: string, older?: boolean) => Promise<void>;
  later: () => Promise<void>;
  read: (key: string, through: number) => Promise<void>;
  connect: (mode: Mode) => Promise<void>;
  disconnect: () => Promise<void>;
  refresh: () => Promise<void>;
  send: (
    key: string,
    text: string,
    reply?: number,
    automatic?: boolean,
  ) => Promise<boolean>;
  accept: (event: Notice) => void;
};

export const charset = (peer: Peer) =>
  peer.native_chat || peer.charset === "Utf8" ? "UTF-8" : "GBK";
const now = () => new Date().toLocaleTimeString("zh-CN", { hour12: false });
const addLog = (log: string[], info: string) =>
  [now() + "  " + info, ...log].slice(0, 100);
const emptyPage: Page = { messages: [], more: false };
const preview = "请打开 uTalk 桌面程序使用局域网通信。浏览器仅支持界面预览。";
let ready: Promise<void> | undefined;
let request = 0;

const offlineFlags = {
  online: false,
  native_chat: false,
  native_file_port: null,
} as const;
function offline(state: Session) {
  const peers: Record<string, Contact> = {};
  for (const contact of Object.values(state.peers)) {
    if (
      contact.seat ||
      contact.remembered ||
      contact.last ||
      contact.details ||
      useDrafts.getState().entries[contact.key]
    )
      peers[contact.key] = { ...contact, ...offlineFlags };
  }
  return {
    anchor: 0,
    mode: null,
    busy: false,
    bound: "",
    waiting: "",
    tcp: false,
    nwt: false,
    profiles: false,
    peers,
    selected: "",
    page: emptyPage,
    loading: false,
    query: "",
    error: "",
  };
}

const matches = (body: string, query: string) =>
  body.toLowerCase().includes(query.toLowerCase());
const merge = (older: Message[], latest: Message[]) => {
  const items = new Map(older.map((m) => [m.id, m]));
  for (const row of latest) items.set(row.id, row);
  return [...items.values()].sort((a, b) => a.id - b.id);
};

export const useSession = create<Session>((set, get) => ({
  muted: [],
  anchor: 0,
  async locate(key, id) {
    const token = ++request;
    set({ loading: true, error: "" });
    try {
      const page = await invoke<Page>("around_message", { key, id });
      if (token === request)
        set((s) => ({
          selected: key,
          query: "",
          page,
          anchor: id,
          loading: false,
          unreadJump: s.unreadJump + 1,
        }));
    } catch (e) {
      if (token === request) set({ loading: false, error: String(e) });
    }
  },
  async manage(key, change) {
    await invoke("manage_messages", { key, change });
    if (change.action === "delete" || change.action === "clear")
      void refreshMarks();
    if (change.action === "mute") {
      set((s) => ({
        muted: [
          ...s.muted.filter((k) => k !== key),
          ...(change.value ? [key] : []),
        ],
      }));
      return;
    }
    if (change.action === "star") {
      set((s) =>
        s.selected === key
          ? {
              page: {
                ...s.page,
                messages: s.page.messages.map((m) =>
                  change.ids.includes(m.id)
                    ? { ...m, starred: change.value }
                    : m,
                ),
              },
            }
          : s,
      );
      return;
    }
    const p = get().peers[key];
    if (!p) return;
    const draft = useDrafts.getState().entries[key];
    if (
      change.action === "clear" ||
      (change.action === "delete" &&
        draft?.reply &&
        change.ids.includes(draft.reply.id))
    ) {
      useDrafts
        .getState()
        .update(
          p,
          change.action === "clear" ? "" : draft?.text || "",
          undefined,
          change.action === "clear" ? undefined : draft?.parts,
        );
    }
    if (change.action === "hide" && draft && !p.last) {
      useDrafts
        .getState()
        .update({ ...p, hidden: true }, draft.text, draft.reply, draft.parts);
    }
    const through =
      change.action === "delete" ? Math.max(...change.ids) : change.through;
    const rows = await invoke<Thread[]>("threads");
    const row = rows.find((t) => t.key === key);
    set((s) => {
      const current = s.peers[key];
      if (!current) return s;
      const newer =
        (current.last?.id ?? 0) > Math.max(through, row?.last.id ?? 0);
      const peers = newer
        ? s.peers
        : {
            ...s.peers,
            [key]: {
              ...current,
              last: row?.last,
              unread: row?.unread ?? 0,
              first_unread: row?.first_unread,
              mentioned: row?.mentioned,
              hidden: row?.hidden ?? change.action === "hide",
            },
          };
      const transfers = s.transfers.filter(
        (t) =>
          t.key !== key ||
          (change.action === "delete"
            ? !change.ids.includes(t.id)
            : change.action !== "clear" || t.id > through),
      );
      return { peers, transfers };
    });
    if (get().selected === key) {
      if (change.action === "hide") get().select("");
      else await get().load(get().query);
    }
  },
  unreadJump: 0,
  mode: null,
  busy: false,
  bound: "",
  waiting: "",
  tcp: false,
  nwt: false,
  profiles: false,
  async inspect() {
    const network = await invoke<NetworkInfo>("network_info");
    set({ network, profiles: network.status.profiles });
  },
  async configure(prefs) {
    const network = await invoke<NetworkInfo>("configure_network", { prefs });
    set({ network, ...network.status });
  },
  async edit(key, details) {
    const current = get().peers[key];
    if (!current) throw Error("联系人已下线");
    const peer = peerInfo(current);
    const saved = await invoke<Profile | null>("save_profile", {
      profile: { key, peer, ...details },
    });
    set((s) => ({
      peers: {
        ...s.peers,
        [key]: {
          ...(s.peers[key] ?? { ...current, online: false }),
          details: saved
            ? {
                alias: saved.alias,
                category: saved.category,
                favorite: saved.favorite,
                pinned: saved.pinned,
              }
            : undefined,
        },
      },
    }));
  },
  error: "",
  selected: "",
  tab: "contacts",
  peers: {},
  progressByMember: {},
  transfers: [],
  directory: "下载 / uTalk",
  async setDirectory(action) {
    const directory = await invoke<string>("download_directory", { action });
    set({ directory });
  },
  log: [],
  page: emptyPage,
  loading: false,
  query: "",
  deviceNick: "uTalk",
  customNick: localStorage.getItem("utalk.nick") || null,
  save(nick) {
    const customNick = nick?.trim() || null;
    if (customNick) localStorage.setItem("utalk.nick", customNick);
    else localStorage.removeItem("utalk.nick");
    set({ customNick, error: "" });
  },
  select(key) {
    if (key === get().selected && key && !get().anchor && !get().query) return;
    request++;
    set({
      selected: key,
      anchor: 0,
      query: "",
      page: emptyPage,
      error: "",
      loading: false,
    });
    if (key) void get().load("");
  },
  async load(query, older = false) {
    const key = get().selected;
    if (!key || (older && (get().loading || !get().page.more))) return;
    const token = ++request;
    const before = older ? get().page.messages[0]?.id : null;
    set({
      loading: true,
      query,
      ...(!older ? { page: emptyPage, anchor: 0 } : {}),
    });
    try {
      const data = await invoke<Page>("history", { key, query, before });
      if (request !== token || get().selected !== key) return;
      // Live notices can arrive while SQLite is serving a page.
      set((s) => ({
        loading: false,
        page: {
          messages: merge(data.messages, s.page.messages),
          more: data.more,
        },
      }));
    } catch (e) {
      if (request === token) set({ loading: false, error: String(e) });
    }
  },
  async later() {
    const { selected: key, page, loading, anchor } = get();
    const after = page.messages.at(-1)?.id;
    if (!key || !anchor || loading || !after) return;
    const token = ++request;
    set({ loading: true });
    try {
      const data = await invoke<Page>("history_after", { key, after });
      if (request !== token || get().selected !== key) return;
      set((s) => ({
        loading: false,
        page: { ...s.page, messages: merge(s.page.messages, data.messages) },
      }));
    } catch (e) {
      if (token === request) set({ loading: false, error: String(e) });
    }
  },
  async read(key, through) {
    try {
      const changed = await invoke<number>("mark_read", { key, through });
      if (!changed) return;
      set((s) => {
        const p = s.peers[key];
        if (!p?.unread) return s;
        return {
          peers: {
            ...s.peers,
            [key]: {
              ...p,
              unread: Math.max(0, p.unread - changed),
              first_unread: changed >= p.unread ? null : p.first_unread,
              mentioned: changed < p.unread && p.mentioned,
            },
          },
        };
      });
    } catch (e) {
      set({ error: String(e) });
    }
  },
  async connect(mode) {
    if (get().busy || get().mode) return;
    if (!isTauri()) {
      set({ error: preview });
      return;
    }
    set({ busy: true, error: "" });
    try {
      await ready;
      set({
        mode,
        peers: refreshRooms(get().peers, mode, get().network?.prefs, true),
        anchor: 0,
        selected: "",
        page: emptyPage,
        query: "",
        loading: false,
        tab: "contacts",
      });
      const status = await invoke<LinkStatus>("connect", {
        local: mode === "local",
        nick: get().customNick ?? get().deviceNick,
      });
      set((s) => ({
        ...status,
        busy: false,
        log:
          mode === "local" ? addLog(s.log, "正在监听 " + status.bound) : s.log,
      }));
    } catch (e) {
      set((s) => ({
        ...offline(s),
        error: String(e),
        log: addLog(s.log, String(e)),
      }));
    }
  },
  async disconnect() {
    if (get().busy) return;
    set({ busy: true });
    try {
      await invoke("disconnect");
      const peers = await loadPeers();
      set((s) => ({
        ...offline(s),
        peers,
        tab: preferredTab(peers),
        log: addLog(s.log, "已断开连接"),
      }));
    } catch (e) {
      set((s) => ({ ...offline(s), error: String(e) }));
    }
  },
  async refresh() {
    if (!get().mode) return get().connect("lan");
    if (get().busy) return;
    set({ busy: true, error: "" });
    try {
      const status = await invoke<LinkStatus>("refresh");
      set((s) => ({
        ...status,
        log: addLog(s.log, status.waiting || "已发送上线通知"),
      }));
    } catch (e) {
      set({ error: String(e) });
    } finally {
      set({ busy: false });
    }
  },
  async send(key, text, reply, automatic = false) {
    const p = get().peers[key];
    if (!p?.online || !canText(p) || p.changed || !get().mode) return false;
    set({ error: "" });
    try {
      if (p.seat) {
        const seat = p.seat;
        const mentions = mentionsFor(seat, text);
        await invoke("post_room", {
          room: target(seat),
          text,
          reply,
          mentions,
          ...(automatic ? { automatic: true } : {}),
        });
      } else if (reply)
        await invoke("reply_message", {
          key,
          peer: peerInfo(p),
          id: reply,
          text,
        });
      else
        await invoke("send_message", {
          peer: peerInfo(p),
          text,
        });
      return true;
    } catch (e) {
      set({ error: String(e) });
      return false;
    }
  },
  accept(event) {
    if (!get().mode) return;
    for (const observer of observers) observer(event);
    if (event.type === "warning") {
      set((s) => ({ error: event.detail, log: addLog(s.log, event.detail) }));
      return;
    }
    if (event.type === "room") {
      const key = "room:" + event.seat.room.id;
      set((s) => ({
        peers: {
          ...s.peers,
          [key]: asRoom(event.seat, s.mode, s.peers[key], s.network?.prefs),
        },
      }));
      return;
    }
    const key = event.key;
    const current = get().peers[key];
    if (event.type === "online") {
      const peer = {
        ...event.peer,
        key,
        online: true,
        remembered:
          event.peer.client === "内网通" &&
          !event.peer.changed &&
          key !== "local:echo",
        unread: current?.unread ?? 0,
        first_unread: current?.first_unread,
        mentioned: current?.mentioned,
        last: current?.last,
        hidden: current?.hidden,
        details: current?.details,
      };
      const peers = { ...get().peers, [key]: peer };
      let follow = false;
      // A 9011 placeholder can become a 2425 contact with a different key.
      // Never move history, drafts or local aliases to a new identity.
      if (peer.remembered) {
        for (const old of Object.values(peers)) {
          if (old.key === key || !old.remembered) continue;
          if (old.nwt_uid && peer.nwt_uid) {
            if (old.nwt_uid !== peer.nwt_uid) {
              if (old.addr === peer.addr && old.online)
                peers[old.key] = { ...old, ...offlineFlags };
              continue;
            }
          } else if (old.addr !== peer.addr) continue;
          if (
            old.last ||
            old.details ||
            useDrafts.getState().entries[old.key]
          ) {
            peers[old.key] = { ...old, remembered: false, ...offlineFlags };
          } else {
            if (
              old.key === get().selected &&
              ((!old.host && !old.user) ||
                (!!peer.nwt_uid && peer.nwt_uid === old.nwt_uid))
            )
              follow = true;
            delete peers[old.key];
          }
        }
      }
      set((s) => ({
        peers,
        log: addLog(
          s.log,
          displayEndpoint(peer) +
            (peer.native_chat
              ? "  内网通" + discoveryLabel(peer) + "已连接"
              : peer.discovery_only
                ? peer.native_profile
                  ? "  已收到内网通名片"
                  : "  已发现内网通设备，等待互通"
                : "  " + peer.client + " 上线 · " + charset(peer)),
        ),
      }));
      if (follow) get().select(key);
      else if (get().mode === "local" && !get().selected) get().select(key);
      return;
    }
    if (!current) return;
    if (event.type === "revised" && event.message.recalled) {
      void refreshMarks();
      const drafts = useDrafts.getState();
      const draft = drafts.entries[key];
      if (draft?.reply?.id === event.message.id)
        drafts.update(current, draft.text, undefined, draft.parts);
    }
    set((s) => {
      const patch = (p: Partial<Contact>, detail: string) => ({
        peers: { ...s.peers, [key]: { ...current, ...p } },
        log: addLog(s.log, displayEndpoint(current) + "  " + detail),
      });
      if (event.type === "offline") {
        if (
          !current.remembered &&
          !current.last &&
          !current.details &&
          !useDrafts.getState().entries[key] &&
          s.selected !== key
        ) {
          const peers = { ...s.peers };
          delete peers[key];
          return {
            peers,
            log: addLog(s.log, displayEndpoint(current) + "  已下线"),
          };
        }
        return patch({ ...offlineFlags, lastSeen: event.last_seen }, "已下线");
      }
      const active = s.selected === key;
      if (event.type === "revised") {
        const m = event.message;
        const progressByMember = { ...s.progressByMember };
        for (const d of m.details?.deliveries ?? [])
          if (d.uid && (m.recalled || d.status !== "pending"))
            delete progressByMember[d.uid];
        const refresh = (old: Message) =>
          old.id === m.id
            ? m
            : m.recalled && old.quote?.target === m.id
              ? { ...old, quote: { ...old.quote, target: null } }
              : old;
        return {
          progressByMember,
          peers: {
            ...s.peers,
            [key]: { ...current, last: current.last && refresh(current.last) },
          },
          ...(active
            ? { page: { ...s.page, messages: s.page.messages.map(refresh) } }
            : {}),
          ...(m.recalled
            ? {
                lastRecall: m.id,
                transfers: s.transfers.filter((t) => t.id !== m.id),
              }
            : m.transfer
              ? {
                  transfers: [
                    {
                      id: m.id,
                      key,
                      item: m.transfer,
                      details: m.details,
                      at: m.at,
                    },
                    ...s.transfers.filter((t) => t.id !== m.id),
                  ].filter((r, i) => i < 100 || activeRecord(r)),
                }
              : {}),
        };
      }
      if (event.type === "message") {
        const m = event.message;
        const incoming = m.status === null;
        const document = directDocument(m);
        const continuing =
          document &&
          current.unread > 0 &&
          current.last?.status === null &&
          document === directDocument(current.last);
        return {
          ...patch(
            {
              last: m,
              hidden: false,
              unread: current.unread + Number(incoming && !continuing),
              first_unread: current.first_unread ?? (incoming ? m.id : null),
              mentioned:
                current.mentioned ||
                !!(
                  incoming &&
                  current.seat &&
                  m.details?.mentions.includes(current.seat.me)
                ),
            },
            (incoming ? "收到" : "发出") + " #" + m.packet,
          ),
          ...(m.transfer
            ? {
                transfers: [
                  {
                    id: m.id,
                    key,
                    item: m.transfer,
                    details: m.details,
                    at: m.at,
                  },
                  ...s.transfers,
                ].filter((r, i) => i < 100 || activeRecord(r)),
              }
            : {}),
          ...(active && !s.anchor && matches(m.text, s.query)
            ? { page: { ...s.page, messages: merge(s.page.messages, [m]) } }
            : {}),
        };
      }
      if (event.type === "transfer") {
        const item = event.item;
        const apply = (m: Message): Message =>
          m.transfer?.uid === item.uid ? { ...m, transfer: item } : m;
        return {
          ...(item.outgoing && key.startsWith("room:")
            ? { progressByMember: { ...s.progressByMember, [item.uid]: item } }
            : {}),
          transfers: s.transfers.map((r) =>
            r.item.uid === item.uid ? { ...r, item } : r,
          ),
          ...(active
            ? { page: { ...s.page, messages: s.page.messages.map(apply) } }
            : {}),
          ...(current.last?.transfer?.uid === item.uid
            ? {
                peers: {
                  ...s.peers,
                  [key]: { ...current, last: apply(current.last) },
                },
              }
            : {}),
        };
      }
      const update = (m: Message): Message =>
        m.id === event.id
          ? { ...m, status: event.delivered ? "delivered" : "timeout" }
          : m;
      return {
        ...patch(
          { last: current.last && update(current.last) },
          (event.delivered ? "已确认" : "超时") + " · 记录 " + event.id,
        ),
        ...(active
          ? { page: { ...s.page, messages: s.page.messages.map(update) } }
          : {}),
      };
    });
  },
}));

function preferredTab(peers: Record<string, Contact>) {
  return Object.values(peers).some(
    (p) => !p.hidden && (p.last || useDrafts.getState().entries[p.key]),
  )
    ? ("recent" as const)
    : ("contacts" as const);
}
type DirectoryEntry = { key: string; peer: Peer; last_seen?: number | null };
const readDirectory = () => invoke<DirectoryEntry[]>("nwt_contacts");
function mergeDirectory(
  peers: Record<string, Contact>,
  entries: DirectoryEntry[],
) {
  for (const { key, peer, last_seen } of entries) {
    const existing = peers[key];
    if (existing?.online) {
      peers[key] = {
        ...existing,
        remembered: true,
        nick:
          existing.discovery_only && !existing.native_profile
            ? peer.nick
            : existing.nick,
        group:
          existing.native_profile || department(existing)
            ? existing.group
            : peer.group,
      };
    } else {
      peers[key] = {
        ...existing,
        ...peer,
        key,
        remembered: true,
        lastSeen: last_seen,
        ...offlineFlags,
        unread: existing?.unread ?? 0,
      };
    }
  }
}
export async function refreshDirectory() {
  const entries = await readDirectory();
  useSession.setState((s) => {
    const peers = { ...s.peers };
    mergeDirectory(peers, entries);
    return { peers };
  });
}
async function loadPeers() {
  const [threads, profiles, directory, rooms] = await Promise.all([
    invoke<Thread[]>("threads"),
    invoke<Profile[]>("contact_profiles"),
    readDirectory(),
    invoke<Seat[]>("room_list").catch(() => [] as Seat[]),
  ]);
  const peers: Record<string, Contact> = {};
  for (const [key, d] of Object.entries(useDrafts.getState().entries)) {
    peers[key] = {
      ...d.peer,
      key,
      hidden: d.hidden,
      unread: 0,
      ...offlineFlags,
    };
  }
  for (const { key, peer, ...details } of profiles)
    peers[key] = { ...peer, key, details, unread: 0, ...offlineFlags };
  for (const {
    key,
    peer,
    last,
    unread,
    hidden,
    first_unread,
    mentioned,
  } of threads)
    peers[key] = {
      ...peer,
      key,
      hidden,
      last,
      unread,
      first_unread,
      mentioned,
      ...offlineFlags,
      details: peers[key]?.details,
    };
  mergeDirectory(peers, directory);
  for (const seat of rooms ?? []) {
    const key = "room:" + seat.room.id;
    peers[key] = asRoom(seat, null, peers[key]);
  }
  return peers;
}

export async function reloadHistory() {
  const [peers, transfers, muted] = await Promise.all([
    loadPeers(),
    invoke<TransferRecord[]>("recent_transfers"),
    invoke<string[]>("muted_threads"),
  ]);
  request++;
  useSession.setState((s) => ({
    ...offline(s),
    peers,
    transfers,
    muted,
    tab: preferredTab(peers),
  }));
}

async function initialize() {
  // A manual WebView reload invalidates its previous event subscription.
  await invoke("disconnect");
  const [peers, transfers, network, muted, deviceNick] = await Promise.all([
    loadPeers(),
    invoke<TransferRecord[]>("recent_transfers"),
    invoke<NetworkInfo>("network_info", { initialize: true }).catch((e) => {
      useSession.setState({ error: String(e) });
      return undefined;
    }),
    invoke<string[]>("muted_threads").catch(() => []),
    invoke<string>("device_nickname").catch(() => "uTalk"),
  ]);
  useSession.setState({
    deviceNick,
    muted,
    transfers,
    peers,
    network,
    tab: preferredTab(peers),
  });
  const [stop, stopLink, stopUnread] = await Promise.all([
    listen<Notice>("utalk-event", (e) =>
      useSession.getState().accept(e.payload),
    ),
    listen<LinkStatus>("utalk-link", ({ payload }) => {
      if (useSession.getState().mode !== "lan") return;
      useSession.setState((s) => ({
        ...payload,
        peers: refreshRooms(s.peers, "lan", s.network?.prefs),
        ...(payload.waiting && {
          peers: Object.fromEntries(
            Object.entries(s.peers).map(([key, p]) => [
              key,
              { ...p, ...offlineFlags },
            ]),
          ),
        }),
        log: addLog(s.log, payload.waiting || "正在监听 " + payload.bound),
      }));
    }),
    listen("utalk-unread", () => {
      const state = useSession.getState();
      const target = Object.values(state.peers)
        .filter((p) => p.unread > 0)
        .sort((a, b) => (b.last?.id ?? 0) - (a.last?.id ?? 0))[0];
      if (!target) return;
      useSession.setState({ tab: "recent" });
      // A notification must never discard an editor draft or close a file prompt.
      if (
        document.querySelector('[role="dialog"]') ||
        document.querySelector<HTMLTextAreaElement>(".conversation textarea")
          ?.value
      )
        return;
      state.select(target.key);
      if (state.selected === target.key && (state.query || state.anchor))
        void state.load("");
      useSession.setState({ unreadJump: state.unreadJump + 1 });
    }),
  ]);
  if (import.meta.hot)
    import.meta.hot.dispose(() => {
      stop();
      stopLink();
      stopUnread();
    });
  return network?.startup;
}
export function startSession() {
  if (!isTauri() || ready) return;
  void useSession
    .getState()
    .setDirectory()
    .catch((e) => useSession.setState({ error: String(e) }));
  const startup = initialize();
  ready = startup.then((auto) => {
    if (auto) void useSession.getState().connect("lan");
  });
  void ready.catch((e) => useSession.setState({ error: String(e) }));
}
