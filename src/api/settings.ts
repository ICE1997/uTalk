import { command, query } from "./transport";
import type { Peer } from "@/types/session";
import type { SecurityInfo } from "@/types/security";
type Setting =
  | "notifications"
  | "closeToTray"
  | "autostart"
  | "acceptShake"
  | "checkUpdates";
export type Settings = Record<Setting, boolean> & {
  trayAvailable: boolean;
};
export const settingsApi = {
  desktop: query<Settings>("desktop_settings"),
  saveDesktop: command<{ setting: Setting; enabled: boolean }, Settings>(
    "set_desktop_setting",
  ),
  security: query<SecurityInfo>("security_info"),
  lock: command<{ active: boolean; lock: boolean }, boolean>("lock_status"),
  unlock: command<{ pin: string }>("unlock"),
  device: command<
    {
      action: "trust" | "forget" | "block" | "unblock";
      peer: Peer;
      confirm: string;
    },
    SecurityInfo
  >("device_action"),
  privacy: command<
    {
      minutes: number;
      days: number;
      previews: boolean;
      current: string;
      pin: string;
    },
    SecurityInfo
  >("set_privacy"),
  expireHistory: query<number>("expire_history"),
  archive: command<{ restore: boolean }, string | null>("history_archive"),
  directory: command<{ action?: "choose" | "reset" }, string>(
    "download_directory",
  ),
};
