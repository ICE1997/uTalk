import { command } from "./transport";
import type { Peer } from "@/types/session";

export const shakeApi = {
  /** 振屏 a 内网通 contact; rejects with busy within 30 s of the last one. */
  send: command<{ key: string; peer: Peer }>("send_shake"),
  /** Shake the native window, first raising it with `raise`; false when it cannot move. */
  window: command<{ raise?: boolean }, boolean>("shake_window"),
};
