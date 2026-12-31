import type { Message, TimelineMark } from "@/types/session";
import { directDocument } from "../stores/session/messageUpdates.ts";

export type TimelineRow = {
  messages: Message[];
  grouped: boolean;
  gallery: boolean;
  unread: boolean;
  date?: string;
  /** Address changes and shakes after the previous row, shown before this one. */
  moves?: TimelineMark[];
};

type TimelineOptions = {
  firstUnread?: number | null;
  anchor: number;
  selecting: boolean;
  searching: boolean;
  /** Address changes and shakes in the loaded range, oldest first. */
  moves?: TimelineMark[];
};

/**
 * Adjacent address changes read as one: the first old address to the last
 * new one, and nothing when it came back. A shake or 密聊 between them stays.
 */
export function collapseMoves(marks: TimelineMark[]): TimelineMark[] {
  const out: TimelineMark[] = [];
  let run: { from: string; to: string; at: number } | null = null;
  const flush = () => {
    if (run && run.from !== run.to) out.push(run);
    run = null;
  };
  for (const m of marks) {
    if ("secret" in m || "mine" in m) {
      flush();
      out.push(m);
    } else if (run) {
      run = { from: run.from, to: m.to, at: m.at };
    } else {
      run = { from: m.from, to: m.to, at: m.at };
    }
  }
  flush();
  return out;
}

const localDay = (at: number) => new Date(at).setHours(0, 0, 0, 0);
const calendar = new Intl.DateTimeFormat("zh-CN");

function sameRun(prev: Message, next: Message) {
  return (
    !!prev.status === !!next.status &&
    prev.details?.author.id === next.details?.author.id &&
    next.at >= prev.at &&
    next.at - prev.at < 120000
  );
}

function photo(m: Message) {
  const item = m.transfer;
  return (
    !m.recalled &&
    !!item?.file.image &&
    !item.folder &&
    item.stage === "completed" &&
    item.file.size <= 16 * 1024 * 1024
  );
}

// Group using local calendar days, not elapsed 24-hour intervals. Format
// dates only for actual separators. Search needs each match independently.
export function groupMessages(
  messages: Message[],
  { firstUnread, anchor, selecting, searching, moves = [] }: TimelineOptions,
): TimelineRow[] {
  const rows: TimelineRow[] = [];
  let k = 0;
  const today = localDay(Date.now());
  const days = messages.map((m) => localDay(m.at));
  for (let i = 0; i < messages.length; i++) {
    const first = messages[i];
    const prev = messages[i - 1];
    const day = days[i];
    const unread = firstUnread === first.id && !searching;
    let n = k;
    while (n < moves.length && moves[n].at <= first.at) n++;
    const moved = moves.slice(k, n);
    const same =
      !!prev &&
      !moved.length &&
      day === days[i - 1] &&
      !searching &&
      !unread &&
      sameRun(prev, first);
    const doc = directDocument(first);
    const shared =
      same &&
      (doc
        ? doc === directDocument(prev)
        : !!first.details?.document &&
          first.details.document === prev.details?.document);
    if (
      shared &&
      prev.recalled &&
      first.recalled &&
      !selecting &&
      anchor !== first.id
    )
      continue;
    k = n;

    const separator =
      !prev || day !== days[i - 1] || first.at - prev.at >= 300000;
    const run = [first];
    if (!searching && !first.recalled && (doc || photo(first))) {
      while (i + 1 < messages.length && (doc || run.length < 9)) {
        const next = messages[i + 1];
        if (
          next.recalled ||
          firstUnread === next.id ||
          (k < moves.length && moves[k].at <= next.at) ||
          day !== days[i + 1] ||
          !sameRun(first, next)
        )
          break;
        // A native document stays together. Independent photos form a
        // gallery of at most nine and never absorb part of a document.
        if (
          doc
            ? directDocument(next) !== doc
            : !photo(next) || directDocument(next)
        )
          break;
        run.push(next);
        i++;
      }
    }
    rows.push({
      messages: run,
      grouped:
        same &&
        !first.recalled &&
        !prev.recalled &&
        (shared || (!first.transfer && !prev.transfer)),
      gallery: run.length > 1 && run.length <= 9 && run.every(photo),
      unread,
      date: separator
        ? day === today
          ? "今天"
          : calendar.format(first.at)
        : undefined,
      ...(moved.length ? { moves: moved } : {}),
    });
  }
  return rows;
}
