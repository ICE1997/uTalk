import type { Editor } from "@tiptap/core";
import { usePersonal, matching } from "@/stores/personal";
import type { Seat } from "@/types/rooms";
import { joined, mention } from "@/lib/rooms";

export type Options = {
  categories?: string[];
  from: number;
  to: number;
  values: string[];
  active: number;
};
/** Phrase (/) or member (@) suggestions for the text before the caret. */
export function candidates(editor: Editor, seat?: Seat): Options | null {
  if (!editor.isFocused || editor.view.composing) return null;
  const { selection, doc } = editor.state;
  if (!selection.empty) return null;
  const to = selection.from;
  const value = doc.textBetween(Math.max(0, to - 66), to, "", " ");
  const slash = /(?:^|\s)\/([^\s/]{0,48})$/u.exec(value);
  if (slash) {
    const entries = matching(usePersonal.getState().phrases, slash[1]).slice(
      0,
      7,
    );
    if (entries.length)
      return {
        from: to - slash[1].length - 1,
        to,
        active: 0,
        values: entries.map((p) => p.body),
        categories: entries.map((p) => p.category),
      };
  }
  if (!seat) return null;
  const match = /(?:^|[\s，。！？、,!?：:；;（）()])@([^\s@]{0,48})$/u.exec(
    value,
  );
  if (!match) return null;
  const query = match[1].toLowerCase();
  const values = joined(seat)
    .filter(
      (m) =>
        m.id !== seat.me &&
        (m.nick.toLowerCase().includes(query) || m.id.includes(query)),
    )
    .slice(0, 7)
    .map((m) => mention(seat, m));
  return values.length
    ? { from: to - match[1].length - 1, to, values, active: 0 }
    : null;
}
