import { command, query } from "./transport";
import type { LinkStatus, NetworkInfo, NetworkPrefs } from "@/types/session";
import type { Report } from "@/types/diagnostics";
export const networkApi = {
  info: query<NetworkInfo>("network_info"),
  initialize: command<{ initialize: true }, NetworkInfo>("network_info"),
  configure: command<{ prefs: NetworkPrefs }, NetworkInfo>("configure_network"),
  connect: command<{ local: boolean; nick: string }, LinkStatus>("connect"),
  disconnect: query("disconnect"),
  refresh: query<LinkStatus>("refresh"),
  nickname: query<string>("device_nickname"),
  trace: command<{ enabled: boolean }>("trace_native"),
  diagnostics: query<Report>("network_diagnostics"),
  exportDiagnostics: query<boolean>("export_diagnostics"),
};
