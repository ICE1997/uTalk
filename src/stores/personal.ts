import { messageApi } from "@/api/messages";
export type { Phrase, Mark } from "@/types/personal";
import type { Mark, Phrase, Marker } from "@/types/personal";
import { create } from "zustand";

export const usePersonal = create<{
  marks: Mark[];
  phrases: Phrase[];
  error: string;
}>(() => ({ marks: [], phrases: [], error: "" }));
let sequence = 0;
export async function refreshMarks() {
  const token = ++sequence;
  try {
    const marks = await messageApi.marks();
    if (sequence === token) usePersonal.setState({ marks, error: "" });
  } catch (e) {
    if (sequence === token)
      usePersonal.setState({ marks: [], error: String(e) });
  }
}
export async function mark(key: string, id: number, change: Marker) {
  try {
    await messageApi.mark({ key, id, change });
  } finally {
    await refreshMarks();
  }
}
export async function refreshPhrases() {
  usePersonal.setState({ phrases: await messageApi.phrases() });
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
