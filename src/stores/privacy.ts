import { settingsApi } from "@/api/settings";
import { onLocked } from "@/api/errors";
export type { SecurityInfo } from "@/types/security";
import type { SecurityInfo } from "@/types/security";
import { isTauri } from "@tauri-apps/api/core";
import { create } from "zustand";
import type { Peer } from "@/types/session";
import { peerInfo, startSession } from "./session";

type State = { info?: SecurityInfo; locked: boolean | null; error: string };
export const useSecurity = create<State>(() => ({
  locked: isTauri() ? null : false,
  error: "",
}));
let started = false;
async function ready() {
  if (!started) {
    const info = await settingsApi.security();
    useSecurity.setState({ info });
    started = true;
    startSession();
  }
  useSecurity.setState({ locked: false, error: "" });
}
let generation = 0;
export async function checkLock(active = false, lock = false) {
  if (!isTauri()) return;
  try {
    const id = ++generation;
    const locked = await settingsApi.lock({ active, lock });
    if (id !== generation) return;
    if (locked) {
      useSecurity.setState({ locked: true, error: "" });
    } else if (useSecurity.getState().locked !== false) await ready();
  } catch (e) {
    useSecurity.setState({ locked: null, error: String(e) });
  }
}
export async function unlock(pin: string) {
  await settingsApi.unlock({ pin });
  generation++;
  await ready();
}
export async function deviceAction(
  action: "trust" | "forget" | "block" | "unblock",
  p: Peer,
  confirm = "",
) {
  const info = await settingsApi.device({
    action,
    peer: peerInfo(p),
    confirm,
  });
  useSecurity.setState({ info });
}
if (isTauri()) {
  void checkLock();
  // A command refused by the desktop's lock guard shows the lock screen at
  // once instead of waiting for the next check.
  onLocked(() => {
    if (useSecurity.getState().locked === false) void checkLock();
  });
}
