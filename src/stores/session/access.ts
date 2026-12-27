import type { StoreApi } from "zustand";
import type { Session } from "@/types/session";

export type SessionStore = Pick<StoreApi<Session>, "setState" | "getState">;
export type SessionAccess = {
  set: SessionStore["setState"];
  get: SessionStore["getState"];
};

const now = () => new Date().toLocaleTimeString("zh-CN", { hour12: false });
export const addLog = (log: string[], info: string) =>
  [now() + "  " + info, ...log].slice(0, 100);
