import { create } from "zustand";
import { messageApi } from "@/api/messages";
import type { Contact } from "@/types/session";
import { peerInfo } from "./session/capabilities";

/** 内网通 3.4.3055 hides its indicator 5 s after the last X_SEND_WRITTING. */
export const TYPING_MS = 5000;
const timers = new Map<string, ReturnType<typeof setTimeout>>();

/** Threads whose peer is typing right now. Never persisted. */
export const useTyping = create<{ keys: Record<string, true> }>(() => ({
  keys: {},
}));

export function peerTyping(key: string) {
  clearTimeout(timers.get(key));
  timers.set(
    key,
    setTimeout(() => peerStopped(key), TYPING_MS),
  );
  if (!useTyping.getState().keys[key])
    useTyping.setState((s) => ({ keys: { ...s.keys, [key]: true } }));
}

export function peerStopped(key: string) {
  clearTimeout(timers.get(key));
  timers.delete(key);
  if (!useTyping.getState().keys[key]) return;
  useTyping.setState((s) => {
    const keys = { ...s.keys };
    delete keys[key];
    return { keys };
  });
}

// The engine sends at most one cue per 3 s; skip the IPC in between.
let lastKey = "";
let lastAt = 0;
export function localTyping(contact: Contact) {
  if (!contact.native_chat || !contact.nwt_uid || !contact.online) return;
  if (contact.seat || contact.fingerprint) return;
  const now = Date.now();
  if (lastKey === contact.key && now - lastAt < 1000) return;
  lastKey = contact.key;
  lastAt = now;
  void messageApi.typing({ peer: peerInfo(contact) }).catch(() => {});
}
