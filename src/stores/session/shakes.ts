import { shakeApi } from "@/api/shake";
import { settingsApi } from "@/api/settings";
import type { Session } from "@/types/session";
import type { SessionAccess } from "./access";
import { peerInfo } from "./capabilities";
import { mayLeave } from "../drafts";

// Shown at once; the desktop also keeps it for the timeline (not counted or searched).
function addShake({ set }: SessionAccess, key: string, mine: boolean) {
  set((s) => ({
    shakes: {
      ...s.shakes,
      [key]: [...(s.shakes[key] ?? []), { at: Date.now(), mine }].slice(-20),
    },
  }));
}

/** Shake the native window, or the page when the window cannot move. */
export async function shakeWindow(raise = false) {
  const moved = await shakeApi.window({ raise }).catch(() => false);
  if (moved) return;
  const root = document.getElementById("root");
  if (!root) return;
  root.classList.remove("shaking");
  void root.offsetWidth;
  root.classList.add("shaking");
  setTimeout(() => root.classList.remove("shaking"), 600);
}

export async function receiveShake(access: SessionAccess, key: string) {
  addShake(access, key, false);
  const settings = await settingsApi.desktop().catch(() => undefined);
  if (settings && !settings.acceptShake) return;
  // Like a notification: never over a draft being written or a dialog.
  const view = access.view.get();
  if (!document.hasFocus() && mayLeave(view.selected)) view.select(key);
  // Like 内网通: bring the window to the front, then shake it.
  await shakeWindow(true);
}

export function shakeActions(access: SessionAccess): Pick<Session, "shake"> {
  return {
    async shake(key) {
      const contact = access.get().peers[key];
      if (!contact) throw Error("联系人已离线");
      await shakeApi.send({ key, peer: peerInfo(contact) });
      addShake(access, key, true);
      void shakeWindow();
    },
  };
}
