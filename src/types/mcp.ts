export type Client = {
  id: string;
  name: string;
  keys: string[];
  all_conversations?: boolean;
  any_file?: boolean;
  days: number;
  connected: boolean;
  can_draft: boolean;
  can_group: boolean;
  can_members: boolean;
  can_attach: boolean;
  tools?: string[] | null;
  expires_at?: number | null;
  action_keyword?: string | null;
  roots: { id: string; path: string }[];
  last_used: number | null;
};
export type Status = {
  enabled: boolean;
  available: boolean;
  warning?: string | null;
  clients: Client[];
  logs: {
    at: number;
    name: string;
    tool: string;
    count: number;
    ok: boolean;
    elapsed_ms?: number;
    error?: string | null;
  }[];
  path: string;
};
export type Grant = {
  id: string | null;
  name: string;
  days: number;
  keys: string[];
  allConversations: boolean;
  anyFile: boolean;
  canDraft: boolean;
  canGroup: boolean;
  canMembers: boolean;
  canAttach: boolean;
  tools: string[] | null;
  expiresAt: number | null;
  actionKeyword: string | null;
  roots: string[];
};

export type Send = {
  send_id: string;
  client: string;
  name: string;
  text: string;
  status: string;
  protocol: string;
  created_at: number;
  attachment?: { name: string } | null;
  error?: string | null;
  deliveries?: {
    id: string;
    name: string;
    status: string;
    retryable: boolean;
  }[];
};
