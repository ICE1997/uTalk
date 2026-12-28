import { command, query } from "./transport";
import type { Peer } from "@/types/session";

export const shakeApi = {
  /** 振屏 a 内网通 contact; rejects with busy within 30 s of the last one. */
  send: command<{ key: string; peer: Peer }>("send_shake"),
  /** Shake the native window; false when it cannot move. */
  window: query<boolean>("shake_window"),
};
