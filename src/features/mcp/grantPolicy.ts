import type { Client, Grant } from "@/types/mcp";
import type { Contact } from "@/types/session";
import { allowedTools, supportsRule, type Expiry } from "./McpTools";
import { future } from "./mcpDates";

export function stamp(ms: number) {
  return new Date(ms).toLocaleString("zh-CN", { hour12: false });
}

export function expired(c: Client, now: number) {
  return c.expires_at != null && c.expires_at <= now;
}

export function eligible(p: Contact) {
  return (
    !p.changed &&
    (p.seat
      ? p.seat.state === "active"
      : !!(p.online || p.last || p.details || p.remembered))
  );
}

// 直发权限还需要对应的工具。can_draft 是沿用的单聊直发字段名。
export function access(
  client: Pick<
    Client,
    | "can_draft"
    | "can_group"
    | "can_attach"
    | "can_members"
    | "any_file"
    | "tools"
    | "action_keyword"
  >,
) {
  const tools = allowedTools(client.tools);
  const has = (tool: string) => tools.includes(tool);
  const attachment = client.can_attach && has("send_attachment");
  const direct =
    client.can_draft &&
    (has("send_message") || has("send_reply") || attachment);
  const group =
    client.can_group &&
    (has("send_group_message") || has("send_reply") || attachment);
  const action = has("create_action");
  const summary =
    [
      direct && "单聊直发",
      group && "群聊直发",
      attachment &&
        (direct || group) &&
        (client.any_file ? "本机文件直发" : "指定目录附件直发"),
      client.can_members && has("list_group_members") && "群成员读取",
      has("list_pending_actions") && "读取待办",
      action && "创建待办",
      has("wait_for_events") && "事件订阅",
      client.action_keyword && "关键词规则",
    ]
      .filter(Boolean)
      .join("、") || (tools.length ? "只读" : "暂无可用工具，请编辑授权");
  return { direct, group, attachment, action, summary };
}

export const modes = ["全部只读", "快捷授权", "自定义"] as const;
type Mode = (typeof modes)[number];

export function initialMode(client?: Client): Mode {
  if (!client) return "全部只读";
  // 旧授权缺少全部会话标志时始终按限定范围处理。空会话列表也不能推断为全部。
  if (!client.all_conversations || client.tools || client.action_keyword)
    return "自定义";
  const { can_draft, can_group, can_members, can_attach, any_file } = client;
  if (can_draft && can_group && can_members && can_attach && any_file)
    return "快捷授权";
  if (!can_draft && !can_group && !can_members && !can_attach)
    return "全部只读";
  return "自定义";
}

type GrantForm = {
  id: string | null;
  mode: Mode;
  name: string;
  days: string;
  all: boolean;
  keys: Set<string>;
  send: boolean;
  group: boolean;
  members: boolean;
  attach: boolean;
  unrestricted: boolean;
  roots: string[];
  customTools: string[] | null;
  keyword: string;
};

// 保留自定义表单的选项便于来回切换，提交时仅取当前方案生效的权限。
// 两种预设都包含未来的会话，只有快捷授权会开放直发和全部本机文件。
export function buildGrant(form: GrantForm): Omit<Grant, "expiresAt"> {
  const custom = form.mode === "自定义";
  const quick = form.mode === "快捷授权";
  const allConversations = !custom || form.all;
  const tools = custom ? form.customTools : null;
  const canAttach = custom ? form.attach : quick;
  const anyFile = canAttach && (quick || form.unrestricted);

  return {
    id: form.id,
    name: form.name.trim(),
    days: Number(form.days),
    allConversations,
    keys: allConversations ? [] : [...form.keys],
    canDraft: custom ? form.send : quick,
    canGroup: custom ? form.group : quick,
    canMembers: custom ? form.members : quick,
    canAttach,
    anyFile,
    roots: canAttach && !anyFile ? form.roots : [],
    tools,
    actionKeyword: (supportsRule(tools) && form.keyword.trim()) || null,
  };
}

export function validateGrant(
  grant: Omit<Grant, "expiresAt">,
  clients: Client[],
  peers: Record<string, Contact> | null,
  expiry: Expiry,
  now: number,
) {
  const {
    id,
    name,
    days,
    keys,
    canDraft: canSend,
    canGroup,
    canMembers,
    canAttach,
    anyFile,
    roots,
    allConversations,
    tools,
    actionKeyword,
  } = grant;
  const invalidKeyword =
    actionKeyword !== null &&
    (Array.from(actionKeyword).length > 32 || /\p{Cc}/u.test(actionKeyword));

  const invalid = peers
    ? keys.filter((k) => !peers[k] || !eligible(peers[k]))
    : [];
  const duplicate = clients.some(
    (c) => c.id !== id && c.name.toLowerCase() === name.toLowerCase(),
  );
  const needsDirect =
    peers !== null &&
    canSend &&
    !keys.some((k) => peers[k] && !peers[k].seat && eligible(peers[k]));
  const needsGroup =
    peers !== null &&
    (canGroup || canMembers) &&
    !keys.some((k) => peers[k]?.seat && eligible(peers[k]));
  const validAttachments =
    !canAttach ||
    ((canSend || canGroup) &&
      (anyFile || (roots.length > 0 && roots.length <= 8)));
  const validConversations =
    allConversations ||
    (keys.length > 0 &&
      keys.length <= 128 &&
      !invalid.length &&
      !needsDirect &&
      !needsGroup);
  const valid =
    !!name &&
    !duplicate &&
    Number.isInteger(days) &&
    days >= 1 &&
    days <= 90 &&
    tools?.length !== 0 &&
    !invalidKeyword &&
    (expiry.mode !== "custom" || future(expiry.custom, now)) &&
    validAttachments &&
    validConversations;

  return { invalid, duplicate, invalidKeyword, needsDirect, needsGroup, valid };
}
