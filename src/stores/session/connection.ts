import { networkApi } from "@/api/network";
import { isTauri } from "@tauri-apps/api/core";
import type { Session } from "@/types/session";
import { refreshRooms } from "@/lib/rooms";
import { useDrafts } from "../drafts";
import { loadPeers, preferredTab } from "./directory";
import { retainedContacts } from "./presence";
import { closeSecrets } from "./secrets";
import {
  addLog,
  commit,
  update,
  type SessionAccess,
  type SessionState,
} from "./access";
import { emptyPage, type PageRequests } from "./paging";

const preview = "浏览器仅供界面预览";

export function offline(state: SessionState) {
  const peers = retainedContacts(state.peers, useDrafts.getState().entries);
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

type Actions = Pick<
  Session,
  "inspect" | "configure" | "connect" | "disconnect" | "refresh"
>;

export function connectionActions(
  access: SessionAccess,
  requests: PageRequests,
  whenReady: () => Promise<void> | undefined,
): Actions {
  const { set, get } = access;
  return {
    async inspect() {
      const network = await networkApi.info();
      set({ network, profiles: network.status.profiles });
    },
    async configure(prefs) {
      const network = await networkApi.configure({ prefs });
      set({ network, ...network.status });
    },
    async connect(mode) {
      if (get().busy || get().mode) return;
      if (!isTauri()) {
        set({ error: preview });
        return;
      }
      set({ busy: true, error: "" });
      try {
        await whenReady();
        requests.invalidate();
        commit(access, {
          mode,
          peers: refreshRooms(get().peers, mode, get().network?.prefs, true),
          anchor: 0,
          selected: "",
          page: emptyPage,
          query: "",
          loading: false,
          tab: "contacts",
        });
        const status = await networkApi.connect({
          local: mode === "local",
          nick: get().customNick ?? get().deviceNick,
        });
        set((s) => ({
          ...status,
          busy: false,
          log:
            mode === "local"
              ? addLog(s.log, "正在监听 " + status.bound)
              : s.log,
        }));
      } catch (e) {
        requests.invalidate();
        closeSecrets(access);
        update(access, (s) => ({
          ...offline(s),
          error: String(e),
          log: addLog(s.log, String(e)),
        }));
      }
    },
    async disconnect() {
      if (get().busy) return;
      requests.invalidate();
      set({ busy: true });
      try {
        await networkApi.disconnect();
        const peers = await loadPeers();
        // A history search may have started while the bridge was disconnecting.
        requests.invalidate();
        closeSecrets(access);
        update(access, (s) => ({
          ...offline(s),
          peers,
          tab: preferredTab(peers),
          log: addLog(s.log, "已断开连接"),
        }));
      } catch (e) {
        requests.invalidate();
        closeSecrets(access);
        update(access, (s) => ({ ...offline(s), error: String(e) }));
      }
    },
    async refresh() {
      if (!get().mode) return get().connect("lan");
      if (get().busy) return;
      set({ busy: true, error: "" });
      try {
        const status = await networkApi.refresh();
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
  };
}
