import type { Seat } from "./rooms";
import type {
  Change,
  Message,
  NetworkInfo,
  NetworkPrefs,
  Notice,
  Page,
  Peer as DesktopPeer,
  Profile,
  Relocation,
  Transfer,
  TransferRecord,
} from "./generated";
export type {
  Adapter,
  Change,
  DirectoryEntry,
  LinkStatus,
  Message,
  NativeStatus,
  NetworkInfo,
  NetworkPrefs,
  Notice,
  Page,
  Profile,
  Relocation,
  Thread,
  Transfer,
  TransferRecord,
} from "./generated";

export type Mode = "local" | "lan";

/** A 振屏 sent or received; kept in the thread. */
export type Shake = { at: number; mine: boolean };
/** A 内网通 密聊 message: shown until the conversation is left, never stored. */
/** A 密聊 message; `lost` when mine went unconfirmed. */
export type Secret = {
  at: number;
  secret: string;
  mine?: boolean;
  lost?: boolean;
};
/** A line between messages, placed by time. */
export type TimelineMark = Relocation | Shake | Secret;

/** Peer fields the desktop fills with a default when they are left out (serde(default)). */
type DefaultedPeerField =
  | "discovery_only"
  | "nwt_uid"
  | "native_profile"
  | "native_info"
  | "native_chat"
  | "native_file_port"
  | "nwt_thread"
  | "clipboard"
  | "replies"
  | "folders"
  | "resume"
  | "reverse"
  | "room_folders"
  | "node"
  | "fingerprint"
  | "changed";

/**
 * A peer as the window holds it. The desktop always sends every field
 * (`DesktopPeer`); entries the window builds itself, such as rooms and drafts,
 * may leave out the fields the desktop defaults.
 */
export type Peer = Omit<DesktopPeer, DefaultedPeerField> &
  Partial<Pick<DesktopPeer, DefaultedPeerField>>;

export type Tab = "recent" | "contacts" | "rooms";

/** The editable part of a contact profile. */
export type Details = Pick<
  Profile,
  "alias" | "category" | "favorite" | "pinned"
>;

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
  /** 振屏 this session, per thread, oldest first. */
  shakes: Record<string, Shake[]>;
  shake: (key: string) => Promise<void>;
  /** 密聊 messages per thread, oldest first. */
  secrets: Record<string, Secret[]>;
  /** Threads where sending is 密聊, until the thread is left. */
  secretOn: Record<string, boolean>;
  secretMode: (key: string, on: boolean) => void;
  sendSecret: (key: string, text: string) => Promise<void>;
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
  /** The open thread's address changes and 振屏, oldest first; shown by time. */
  moves: TimelineMark[];
  loading: boolean;
  locate: (key: string, id: number) => Promise<void>;
  select: (key: string) => void;
  load: (query: string, older?: boolean) => Promise<void>;
  later: () => Promise<void>;
};
