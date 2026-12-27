import { invoke, isTauri } from "@tauri-apps/api/core";
import { create } from "zustand";
import type { Peer } from "@/types/session";
import { peerInfo, startSession } from "./session";

export type SecurityInfo = {
  fingerprint: string;
  policy: { trusted: Peer[]; blocked: Peer[] };
  previews: boolean;
  minutes: number;
  days: number;
};
type State = { info?: SecurityInfo; locked: boolean | null; error: string };
export const useSecurity = create<State>(() => ({
  locked: isTauri() ? null : false,
  error: "",
}));
let started = false;
async function ready() {
  if (!started) {
    const info = await invoke<SecurityInfo>("security_info");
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
    const locked = await invoke<boolean>("lock_status", { active, lock });
    if (id !== generation) return;
    if (locked) {
      useSecurity.setState({ locked: true, error: "" });
    } else if (useSecurity.getState().locked !== false) await ready();
  } catch (e) {
    useSecurity.setState({ locked: null, error: String(e) });
  }
}
export async function unlock(pin: string) {
  await invoke("unlock", { pin });
  generation++;
  await ready();
}
export async function deviceAction(
  action: "trust" | "forget" | "block" | "unblock",
  p: Peer,
  confirm = "",
) {
  const info = await invoke<SecurityInfo>("device_action", {
    action,
    peer: peerInfo(p),
    confirm,
  });
  useSecurity.setState({ info });
}
if (isTauri()) void checkLock();
