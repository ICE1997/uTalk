import { command, query } from "./transport";
import type { Change, Page, Peer, Thread } from "@/types/session";
import type { Mark, Marker, Phrase } from "@/types/personal";
import type {
  Relocation,
  SearchFilter,
  SearchPage,
  Shake,
} from "@/types/generated";
type ThreadKey = { key: string };
type MessageRef = ThreadKey & { id: number };
type Day = {
  first: number | null;
  count: number;
  previous: number | null;
  next: number | null;
};
export type { SearchHit } from "@/types/generated";
export type Origin = ThreadKey & { ids: number[] };
export type RoomTarget = { id: string; version: number };
export const messageApi = {
  threads: query<Thread[]>("threads"),
  muted: query<string[]>("muted_threads"),
  around: command<MessageRef, Page>("around_message"),
  history: command<ThreadKey & { query: string; before: number | null }, Page>(
    "history",
  ),
  after: command<ThreadKey & { after: number }, Page>("history_after"),
  relocations: command<ThreadKey, Relocation[]>("relocations"),
  shakes: command<ThreadKey, Shake[]>("shakes"),
  day: command<ThreadKey & { start: number; end: number }, Day>("history_day"),
  /** One page of hits; pass `next` as `before` to continue, null at the end. */
  search: command<{ filter: SearchFilter }, SearchPage>("search_messages"),
  manage: command<ThreadKey & { change: Change }>("manage_messages"),
  read: command<ThreadKey & { through: number }, number>("mark_read"),
  unread: command<ThreadKey, number>("mark_unread"),
  send: command<{ peer: Peer; text: string; source?: Origin }>("send_message"),
  typing: command<{ peer: Peer }>("native_typing"),
  reply: command<MessageRef & { peer: Peer; text: string }>("reply_message"),
  recall: command<MessageRef>("recall_message"),
  forwardDirect: command<
    {
      plan: {
        source: string;
        peer: Peer;
        target: { key: string; wait: boolean };
        items: { ids: number[]; text?: string }[];
      };
    },
    { queued: boolean; errors: (string | null)[] }
  >("forward_direct"),
  forwardFile: command<MessageRef & { peer: Peer; room?: RoomTarget }>(
    "forward_file",
  ),
  canEncode: command<{ text: string; charset: string }, boolean>("can_encode"),
  exportChat: command<
    {
      options: ThreadKey & {
        name: string;
        from: number;
        until: number;
        through: number;
        html: boolean;
        offset: number;
      };
    },
    { count: number; path: string } | null
  >("export_chat"),
  marks: query<Mark[]>("message_marks"),
  mark: command<MessageRef & { change: Marker }>("mark_message"),
  phrases: query<Phrase[]>("list_phrases"),
  removePhrase: command<{ id: number }>("remove_phrase"),
  savePhrase: command<{ id: number | null; category: string; body: string }>(
    "save_phrase",
  ),
};
