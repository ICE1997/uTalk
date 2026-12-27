import { invoke } from "@tauri-apps/api/core";
import { create } from "zustand";

export type Phrase = { id: number; category: string; body: string };
export type Mark = {
  key: string;
  id: number;
  excerpt: string;
  pinned: boolean;
  due: number | null;
  notified: boolean;
  action?: string | null;
};
type Marker =
  | { kind: "finish_action" }
  | { kind: "pin"; pinned: boolean }
  | { kind: "remind"; due: number | null };
export const usePersonal = create<{
  marks: Mark[];
  phrases: Phrase[];
  error: string;
}>(() => ({ marks: [], phrases: [], error: "" }));
let sequence = 0;
export async function refreshMarks() {
  const token = ++sequence;
  try {
    const marks = await invoke<Mark[]>("message_marks");
    if (sequence === token) usePersonal.setState({ marks, error: "" });
  } catch (e) {
    if (sequence === token)
      usePersonal.setState({ marks: [], error: String(e) });
  }
}
export async function mark(key: string, id: number, change: Marker) {
  try {
    await invoke("mark_message", { key, id, change });
  } finally {
    await refreshMarks();
  }
}
export async function refreshPhrases() {
  usePersonal.setState({ phrases: await invoke<Phrase[]>("list_phrases") });
}
export function matching(phrases: Phrase[], query: string) {
  const q = query.trim().toLowerCase();
  return phrases.filter(
    (p) =>
      !q ||
      p.category.toLowerCase().includes(q) ||
      p.body.toLowerCase().includes(q),
  );
}
