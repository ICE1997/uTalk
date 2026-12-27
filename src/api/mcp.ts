import { command, query } from "./transport";
import type { Grant, Status, Send } from "@/types/mcp";
type ClientRef = { id: string };
type Configuration = { config: string | null };
export const mcpApi = {
  status: query<Status>("mcp_status"),
  toggle: command<{ enabled: boolean }>("mcp_toggle"),
  grant: command<Grant, Configuration>("mcp_grant"),
  reset: command<ClientRef, Configuration>("mcp_reset"),
  revoke: command<ClientRef>("mcp_revoke"),
  pickRoot: query<string | null>("mcp_pick_root"),
  locate: command<{ reference: string }, { key: string; id: number }>(
    "mcp_locate",
  ),
  sends: query<Send[]>("mcp_sends"),
  retry: command<{ sendId: string; members: string[] }>("mcp_retry_send"),
};
