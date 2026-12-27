import { create } from "zustand";
import type { Session } from "@/types/session";
import { connectionActions } from "./session/connection";
import { historyActions } from "./session/history";
import { messageActions } from "./session/messages";
import { settingsActions } from "./session/settings";
import { acceptNotice } from "./session/notices";
import { initialize, reload } from "./session/lifecycle";
import { emptyPage, pageRequests } from "./session/paging";
import type { SessionAccess } from "./session/access";
import { isTauri } from "@tauri-apps/api/core";

export {
  peerInfo,
  displayName,
  displayEndpoint,
  canText,
  canFiles,
  canFolders,
  nativeStatus,
  discoveryLabel,
  charset,
  inProgress,
  groupRecipients,
  activeRecord,
} from "./session/capabilities";
export { watchNotices } from "./session/notices";

const requests = pageRequests();
let ready: Promise<void> | undefined;

// 各模块只提供动作，仍由同一份 Zustand 状态原子更新联系人、消息和传输进度。
export const useSession = create<Session>((set, get) => {
  const access: SessionAccess = { set, get };
  return {
    muted: [],
    anchor: 0,
    unreadJump: 0,
    mode: null,
    busy: false,
    bound: "",
    waiting: "",
    tcp: false,
    nwt: false,
    profiles: false,
    error: "",
    selected: "",
    tab: "contacts",
    peers: {},
    progressByMember: {},
    transfers: [],
    directory: "下载 / uTalk",
    log: [],
    page: emptyPage,
    loading: false,
    query: "",
    deviceNick: "uTalk",
    customNick: localStorage.getItem("utalk.nick") || null,

    ...connectionActions(access, requests, () => ready),
    ...historyActions(access, requests),
    ...messageActions(access),
    ...settingsActions(access),
    accept: (event) => acceptNotice(access, event),
  };
});

export function reloadHistory() {
  return reload(useSession, requests);
}

export function startSession() {
  if (!isTauri() || ready) return;
  void useSession
    .getState()
    .setDirectory()
    .catch((e) => useSession.setState({ error: String(e) }));
  // 先建立桌面事件订阅，再允许自动连接。StrictMode 重入时复用同一次初始化。
  const startup = initialize(useSession);
  ready = startup.then((auto) => {
    if (auto) void useSession.getState().connect("lan");
  });
  void ready.catch((e) => useSession.setState({ error: String(e) }));
}
