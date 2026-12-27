import { subscription } from "./transport";
import type { Notice, LinkStatus } from "@/types/session";
export type DragInfo = [[number, number] | null, string | null];
export type ArchiveProgress = {
  stage: "backup" | "safety" | "restore";
  percent: number;
};
export const desktopEvents = {
  archive: subscription<ArchiveProgress>("utalk-archive-progress"),
  notice: subscription<Notice>("utalk-event"),
  link: subscription<LinkStatus>("utalk-link"),
  unread: subscription("utalk-unread"),
  outbox: subscription<string>("utalk-outbox"),
  drag: subscription<DragInfo>("utalk-drag"),
  reminder: subscription("utalk-reminder"),
  openReminders: subscription("utalk-open-reminders"),
  mcpSends: subscription("mcp-sends"),
};
