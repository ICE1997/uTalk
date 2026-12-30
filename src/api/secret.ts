import { command } from "./transport";
import type { Peer } from "@/types/session";

export const secretApi = {
  /** 密聊 to a 内网通 contact; true once it confirms receipt. */
  send: command<{ key: string; peer: Peer; text: string }, boolean>(
    "send_secret",
  ),
};
