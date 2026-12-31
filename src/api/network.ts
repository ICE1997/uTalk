import { command, query, subscription } from "./transport";
import type { LinkStatus, NetworkInfo, NetworkPrefs } from "@/types/session";
import type { Report } from "@/types/diagnostics";
import type { ScanFound } from "@/types/generated/ScanFound";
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
  scan: command<{ range: string }, ScanFound[]>("scan_networks"),
  stopScan: query("stop_scan"),
  scanProgress: subscription<{ done: number; total: number }>(
    "utalk-scan-progress",
  ),
};
