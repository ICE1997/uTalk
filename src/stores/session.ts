import { create } from "zustand";
import type { Session, View } from "@/types/session";
import { connectionActions } from "./session/connection";
import { historyActions, readAction } from "./session/history";
import { messageActions } from "./session/messages";
import { settingsActions } from "./session/settings";
import { acceptNotice } from "./session/notices";
import { shakeActions } from "./session/shakes";
import { secretActions } from "./session/secrets";
import { initialize, reload } from "./session/lifecycle";
import { relocate } from "./session/relocation";
import type { Relocated } from "@/types/generated";
import type { SessionAccess } from "./session/access";
import { emptyPage, pageRequests } from "./session/paging";
import { isTauri } from "@tauri-apps/api/core";

export {
  peerInfo,
  displayName,
  displayEndpoint,
  clientName,
  takesFolders,
  canText,
  canFiles,
  canFolders,
  nativeStatus,
  discoveryLabel,
  charset,
  inProgress,
  groupRecipients,
  activeRecord,
  discoveredPeers,
} from "./session/capabilities";
export { watchNotices } from "./session/notices";

let ready: Promise<void> | undefined;
// Searches, jumps and paging share one window; see pageRequests.
const requests = pageRequests();

// 各模块只提供动作。两份 Zustand 状态：useSession 存领域数据（联系人、传输、
// 连接），useView 存界面状态（标签页、打开的会话与消息窗口），各自订阅互不牵连。
// Calls go through the stores defined below, so actions may be built first.
const access: SessionAccess = {
  set: (patch) => useSession.setState(patch),
  get: () => useSession.getState(),
  view: {
    set: (patch) => useView.setState(patch),
    get: () => useView.getState(),
  },
};

export const useSession = create<Session>(() => ({
  muted: [],
  mode: null,
  busy: false,
  bound: "",
  waiting: "",
  tcp: false,
  nwt: false,
  profiles: false,
  error: "",
  peers: {},
  progressByMember: {},
  transfers: [],
  directory: "下载 / uTalk",
  log: [],
  deviceNick: "uTalk",
  customNick: localStorage.getItem("utalk.nick") || null,
  shakes: {},
  secrets: {},
  secretOn: {},

  ...connectionActions(access, requests, () => ready),
  ...readAction(access),
  ...messageActions(access),
  ...settingsActions(access),
  ...shakeActions(access),
  ...secretActions(access),
  accept: (event) => acceptNotice(access, event),
}));

export const useView = create<View>(() => ({
  tab: "contacts",
  selected: "",
  query: "",
  anchor: 0,
  unreadJump: 0,
  page: emptyPage,
  moves: [],
  loading: false,
  ...historyActions(access, requests),
}));

export function applyRelocation(result: Relocated) {
  relocate(access, result);
}

export function reloadHistory() {
  return reload(access, requests);
}

export function startSession() {
  if (!isTauri() || ready) return;
  void useSession
    .getState()
    .setDirectory()
    .catch((e) => useSession.setState({ error: String(e) }));
  // 先建立桌面事件订阅，再允许自动连接。StrictMode 重入时复用同一次初始化。
  const startup = initialize(access);
  ready = startup.then((auto) => {
    if (auto) void useSession.getState().connect("lan");
  });
  void ready.catch((e) => useSession.setState({ error: String(e) }));
}
