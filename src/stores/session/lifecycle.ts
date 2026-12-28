import { transferApi } from "@/api/transfers";
import { messageApi } from "@/api/messages";
import { networkApi } from "@/api/network";
import { desktopEvents } from "@/api/events";
import { refreshRooms } from "@/lib/rooms";
import type { LinkStatus } from "@/types/session";
import { addLog, update, type SessionAccess } from "./access";
import { loadPeers, preferredTab } from "./directory";
import { offline } from "./connection";
import { useDrafts } from "../drafts";
import type { PageRequests } from "./paging";
import { offlineFlags } from "./presence";
import { relocate } from "./relocation";

export async function reload(access: SessionAccess, requests: PageRequests) {
  const [peers, transfers, muted] = await Promise.all([
    loadPeers(),
    transferApi.recent(),
    messageApi.muted(),
  ]);
  requests.invalidate();
  update(access, (s) => ({
    ...offline(s),
    peers,
    transfers,
    muted,
    tab: preferredTab(peers),
  }));
}

function updateLink({ set, get }: SessionAccess, status: LinkStatus) {
  if (get().mode !== "lan") return;
  set((state) => ({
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

function openUnread({ get, view }: SessionAccess) {
  const target = Object.values(get().peers)
    .filter((contact) => contact.unread > 0)
    .sort((a, b) => (b.last?.id ?? 0) - (a.last?.id ?? 0))[0];
  if (!target) return;
  const state = view.get();
  view.set({ tab: "recent" });
  // 通知不能覆盖编辑中的草稿或关闭未处理的文件弹窗。
  if (
    document.querySelector('[role="dialog"]') ||
    useDrafts.getState().entries[state.selected]
  )
    return;
  state.select(target.key);
  if (state.selected === target.key && (state.query || state.anchor))
    void state.load("");
  view.set({ unreadJump: state.unreadJump + 1 });
}

export async function initialize(access: SessionAccess) {
  const { set, get } = access;
  // 手动刷新 WebView 后旧订阅已经失效。先断开旧会话，再载入数据并注册新监听器。
  await networkApi.disconnect();
  const [peers, transfers, network, muted, deviceNick] = await Promise.all([
    loadPeers(),
    transferApi.recent(),
    networkApi.initialize({ initialize: true }).catch((e) => {
      set({ error: String(e) });
      return undefined;
    }),
    messageApi.muted().catch(() => []),
    networkApi.nickname().catch(() => "uTalk"),
  ]);
  set({ deviceNick, muted, transfers, peers, network });
  access.view.set({ tab: preferredTab(peers) });

  const [stop, stopLink, stopUnread, stopMoves] = await Promise.all([
    desktopEvents.notice(({ payload }) => get().accept(payload)),
    desktopEvents.link(({ payload }) => updateLink(access, payload)),
    desktopEvents.unread(() => openUnread(access)),
    desktopEvents.relocated(({ payload }) => relocate(access, payload)),
  ]);
  if (import.meta.hot)
    import.meta.hot.dispose(() => {
      stop();
      stopLink();
      stopUnread();
      stopMoves();
    });
  return network?.startup;
}
