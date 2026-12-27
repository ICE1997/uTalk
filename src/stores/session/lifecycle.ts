import { transferApi } from "@/api/transfers";
import { messageApi } from "@/api/messages";
import { networkApi } from "@/api/network";
import { desktopEvents } from "@/api/events";
import { refreshRooms } from "@/features/groups/rooms";
import type { LinkStatus } from "@/types/session";
import { addLog, type SessionStore } from "./access";
import { loadPeers, preferredTab } from "./directory";
import { offline } from "./connection";
import { useDrafts } from "../drafts";
import type { PageRequests } from "./paging";
import { offlineFlags } from "./presence";

export async function reload(store: SessionStore, requests: PageRequests) {
  const [peers, transfers, muted] = await Promise.all([
    loadPeers(),
    transferApi.recent(),
    messageApi.muted(),
  ]);
  requests.invalidate();
  store.setState((s) => ({
    ...offline(s),
    peers,
    transfers,
    muted,
    tab: preferredTab(peers),
  }));
}

function updateLink(store: SessionStore, status: LinkStatus) {
  if (store.getState().mode !== "lan") return;
  store.setState((state) => ({
    ...status,
    peers: status.waiting
      ? Object.fromEntries(
          Object.entries(state.peers).map(([key, contact]) => [
            key,
            { ...contact, ...offlineFlags },
          ]),
        )
      : refreshRooms(state.peers, "lan", state.network?.prefs),
    log: addLog(state.log, status.waiting || "正在监听 " + status.bound),
  }));
}

function openUnread(store: SessionStore) {
  const state = store.getState();
  const target = Object.values(state.peers)
    .filter((contact) => contact.unread > 0)
    .sort((a, b) => (b.last?.id ?? 0) - (a.last?.id ?? 0))[0];
  if (!target) return;
  store.setState({ tab: "recent" });
  // 通知不能覆盖编辑中的草稿或关闭未处理的文件弹窗。
  if (
    document.querySelector('[role="dialog"]') ||
    useDrafts.getState().entries[state.selected]
  )
    return;
  state.select(target.key);
  if (state.selected === target.key && (state.query || state.anchor))
    void state.load("");
  store.setState({ unreadJump: state.unreadJump + 1 });
}

export async function initialize(store: SessionStore) {
  // 手动刷新 WebView 后旧订阅已经失效。先断开旧会话，再载入数据并注册新监听器。
  await networkApi.disconnect();
  const [peers, transfers, network, muted, deviceNick] = await Promise.all([
    loadPeers(),
    transferApi.recent(),
    networkApi.initialize({ initialize: true }).catch((e) => {
      store.setState({ error: String(e) });
      return undefined;
    }),
    messageApi.muted().catch(() => []),
    networkApi.nickname().catch(() => "uTalk"),
  ]);
  store.setState({
    deviceNick,
    muted,
    transfers,
    peers,
    network,
    tab: preferredTab(peers),
  });

  const [stop, stopLink, stopUnread] = await Promise.all([
    desktopEvents.notice(({ payload }) => store.getState().accept(payload)),
    desktopEvents.link(({ payload }) => updateLink(store, payload)),
    desktopEvents.unread(() => openUnread(store)),
  ]);
  if (import.meta.hot)
    import.meta.hot.dispose(() => {
      stop();
      stopLink();
      stopUnread();
    });
  return network?.startup;
}
