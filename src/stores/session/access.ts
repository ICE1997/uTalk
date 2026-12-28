import type { StoreApi } from "zustand";
import type { Session, View } from "@/types/session";

type Access<T> = {
  set: (patch: Partial<T> | ((state: T) => Partial<T>)) => void;
  get: () => T;
};
export type SessionStore = Pick<StoreApi<Session>, "setState" | "getState">;
/** Action modules write domain data through set/get and the window through view. */
export type SessionAccess = Access<Session> & { view: Access<View> };

/** Both stores read as one snapshot, for updates that touch the open window. */
export type SessionState = Session & View;

const viewKeys = new Set<string>([
  "tab",
  "selected",
  "query",
  "anchor",
  "unreadJump",
  "page",
  "loading",
]);

export function snapshot({ get, view }: SessionAccess): SessionState {
  return { ...get(), ...view.get() };
}

/** Split one patch between the domain store and the view store. */
export function commit(
  { set, view }: SessionAccess,
  patch: Partial<SessionState>,
) {
  const domain: Partial<Session> = {};
  const shown: Partial<View> = {};
  let hasDomain = false;
  let hasView = false;
  for (const [key, value] of Object.entries(patch)) {
    if (viewKeys.has(key)) {
      (shown as Record<string, unknown>)[key] = value;
      hasView = true;
    } else {
      (domain as Record<string, unknown>)[key] = value;
      hasDomain = true;
    }
  }
  if (hasDomain) set(domain);
  if (hasView) view.set(shown);
}

/** Apply a reducer over both stores; returning the snapshot itself changes nothing. */
export function update(
  access: SessionAccess,
  next: (state: SessionState) => Partial<SessionState>,
) {
  const state = snapshot(access);
  const patch = next(state);
  if (patch !== state) commit(access, patch);
}

const now = () => new Date().toLocaleTimeString("zh-CN", { hour12: false });
export const addLog = (log: string[], info: string) =>
  [now() + "  " + info, ...log].slice(0, 100);
