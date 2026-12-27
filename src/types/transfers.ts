export type Choice = {
  kind: "file";
  token: string;
  name: string;
  size: number;
  items?: number | null;
  picture?: boolean;
  url?: string;
};

export type Filter = {
  key?: string;
  status:
    | "all"
    | "active"
    | "waiting"
    | "offline"
    | "interrupted"
    | "completed"
    | "failed"
    | "cancelled"
    | "rejected";
  query: string;
  outgoing?: boolean;
  images: boolean;
};

export type Limits = {
  parallel: number;
  uploadKib: number;
  downloadKib: number;
};
