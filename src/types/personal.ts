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
export type Marker =
  | { kind: "finish_action" }
  | { kind: "pin"; pinned: boolean }
  | { kind: "remind"; due: number | null };
