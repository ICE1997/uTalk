import type { Seat, PostDetails } from "./rooms";

export type NativeStatus = "available" | "busy" | "meeting" | "away";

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

export type LinkStatus = {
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

export type Profile = Details & { key: string; peer: Peer };

export type Peer = {
  discovery_only?: boolean;
  nwt_uid?: string | null;
  native_profile?: boolean;
  native_info?: {
    groups?: boolean;
    folder_port?: number | null;
    signature: string;
    status: NativeStatus | null;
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
  outbox_managed?: boolean;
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

export type Message = {
  device?: string | null;
  document_id?: string;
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

export type Thread = {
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

export type Page = { messages: Message[]; more: boolean };

export type Notice =
  | { type: "room"; seat: Seat }
  | { type: "revised"; key: string; message: Message }
  | { type: "online"; key: string; peer: Peer }
  | { type: "offline"; key: string; last_seen?: number | null }
  | { type: "warning"; detail: string }
  | { type: "message"; key: string; message: Message }
  | { type: "transfer"; key: string; item: Transfer }
  | {
      type: "receipt";
      key: string;
      id: number;
      batch_item?: string;
      delivered: boolean;
    };

export type Change =
  | { action: "delete"; ids: number[] }
  | { action: "star"; ids: number[]; value: boolean }
  | { action: "hide" | "clear"; through: number }
  | { action: "mute"; value: boolean };

/** Domain data shared by every screen: devices, contacts, transfers, the link. */
export type Session = {
  muted: string[];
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
  peers: Record<string, Contact>;
  progressByMember: Record<string, Transfer>;
  transfers: TransferRecord[];
  lastRecall?: number;
  directory: string;
  setDirectory: (action?: "choose" | "reset") => Promise<void>;
  log: string[];
  save: (nick: string | null) => void;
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

/** What the window shows: the list tab and the open conversation's window. */
export type View = {
  tab: Tab;
  selected: string;
  /** The history search typed in the open conversation. */
  query: string;
  /** The message the window is centred on; 0 follows the newest. */
  anchor: number;
  unreadJump: number;
  page: Page;
  loading: boolean;
  locate: (key: string, id: number) => Promise<void>;
  select: (key: string) => void;
  load: (query: string, older?: boolean) => Promise<void>;
  later: () => Promise<void>;
};

export type DirectoryEntry = {
  key: string;
  peer: Peer;
  last_seen?: number | null;
};
