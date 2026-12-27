import { contactApi } from "@/api/contacts";
import { settingsApi } from "@/api/settings";
import type { Session } from "@/types/session";
import { peerInfo } from "./capabilities";
import type { SessionAccess } from "./access";

type Actions = Pick<Session, "edit" | "setDirectory" | "save">;

export function settingsActions({ get, set }: SessionAccess): Actions {
  return {
    async edit(key, details) {
      const current = get().peers[key];
      if (!current) throw Error("联系人已下线");
      const peer = peerInfo(current);
      const saved = await contactApi.saveProfile({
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
    async setDirectory(action) {
      const directory = await settingsApi.directory({ action });
      set({ directory });
    },
    save(nick) {
      const customNick = nick?.trim() || null;
      if (customNick) localStorage.setItem("utalk.nick", customNick);
      else localStorage.removeItem("utalk.nick");
      set({ customNick, error: "" });
    },
  };
}
