import { command, query } from "./transport";
import type { Composition } from "./transfers";
import type { Peer } from "@/types/session";
import type { Item, Attachment } from "@/types/outbox";
type QueueEntry = { key: string; id: number };
type Schedule = { manual: boolean; ttl: number | null; id?: number | null };
type Offer = { key: string; peer: Peer; schedule: Schedule };
export const outboxApi = {
  keys: query<string[]>("queued_thread_keys"),
  texts: command<{ key: string }, Item[]>("queued_texts"),
  files: query<Item[]>("queued_files"),
  pick: command<
    { folder: boolean },
    (Pick<Attachment, "size" | "items"> & { token: string; name: string })[]
  >("pick_pending"),
  enqueueComposition: command<{ draft: Omit<Composition, "room"> }>(
    "enqueue_composition",
  ),
  enqueueFiles: command<Offer & { tokens: string[] }>("enqueue_files"),
  enqueueText: command<Offer & { text: string }>("enqueue_text"),
  cancel: command<QueueEntry>("cancel_queued"),
  cancelTexts: command<{ key: string; ids: number[] }, number>(
    "cancel_pending_texts",
  ),
  submit: command<QueueEntry & { peer: Peer }>("submit_queued"),
};
