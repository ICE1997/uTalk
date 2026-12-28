import type { QueuedItem } from "./generated";
export type { QueuedFile as Attachment } from "./generated";

/** A queued text or attachment. The desktop sends `state` as text. */
export type Item = Omit<QueuedItem, "state"> & {
  state:
    | "waiting"
    | "changed"
    | "manual"
    | "expired"
    | "sending"
    | "failed"
    | "unknown";
};
