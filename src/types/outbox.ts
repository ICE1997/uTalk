export type Attachment = {
  size: number;
  items?: number | null;
  attempts: number;
};
export type Item = {
  key: string;
  mcp?: boolean;
  forwarded?: boolean;
  reply?: number | null;
  body_limit?: number;
  images?: number;
  file?: Attachment | null;
  id: number;
  body: string;
  state:
    | "waiting"
    | "changed"
    | "manual"
    | "expired"
    | "sending"
    | "failed"
    | "unknown";
  expires?: number | null;
};
