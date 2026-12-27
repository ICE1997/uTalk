import { Select } from "./components/ui/select";
import { useEffect, useState, useMemo, type ReactNode } from "react";
import { invoke, isTauri } from "@tauri-apps/api/core";
import { Switch } from "@base-ui/react/switch";
import {
  ArrowLeft,
  Check,
  Copy,
  FolderOpen,
  KeyRound,
  MessageSquareText,
  PlugZap,
  Plus,
  RefreshCw,
  Search,
  ShieldCheck,
  UsersRound,
  X,
} from "lucide-react";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import {
  DialogDescription,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { displayName, useSession, type Contact } from "./session";
import { groupType } from "./rooms";
import {
  allowedTools,
  supportsRule,
  deadline,
  ExpiryEditor,
  ToolPicker,
  toolNames,
  totalTools,
  type Expiry,
} from "./McpTools";
import { future, useExpiryClock } from "./mcpDates";
import McpSends from "./McpSends";
import "./mcp.css";

type Client = {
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
type Status = {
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
type View =
  | { page: "main" }
  | { page: "edit"; client?: Client }
  | { page: "reset" | "revoke"; client: Client }
  | { page: "copy"; config: string; name: string };
type Grant = {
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

// Format only on demand. Never surface JSON parse errors containing the token.
function codexToml(config: string) {
  try {
    const servers = JSON.parse(config).mcpServers;
    const names = Object.keys(servers);
    const key = names[0];
    if (names.length !== 1 || !key || /[^A-Za-z0-9-]/.test(key)) throw Error();
    const { command, args, env } = servers[key];
    const token = env.UTALK_MCP_TOKEN;
    if (
      typeof command !== "string" ||
      !command ||
      !Array.isArray(args) ||
      args.length !== 2 ||
      args[0] !== "--endpoint" ||
      typeof args[1] !== "string" ||
      !/^[0-9a-f]{32}$/.test(args[1]) ||
      typeof token !== "string" ||
      !/^[0-9a-f]{64}$/.test(token)
    )
      throw Error();
    const quote = (s: string) =>
      JSON.stringify(s).replaceAll("\u007f", "\\u007f");
    return [
      "[mcp_servers." + key + "]",
      "command = " + quote(command),
      "args = [" + args.map(quote).join(", ") + "]",
      "env = { UTALK_MCP_TOKEN = " + quote(token) + " }",
      "",
    ].join("\n");
  } catch {
    throw Error("无法生成 Codex 配置，请检查应用版本。");
  }
}

function eligible(p: Contact) {
  return (
    !p.changed &&
    (p.seat
      ? p.seat.state === "active"
      : !!(p.online || p.last || p.details || p.remembered))
  );
}

function Permission({
  label,
  enabled,
  change,
  disabled,
}: {
  label: string;
  enabled: boolean;
  change: (permission: boolean) => void;
  disabled: boolean;
}) {
  return (
    <label>
      {label}
      <Switch.Root
        className="setting-switch"
        aria-label={label}
        checked={enabled}
        disabled={disabled}
        onCheckedChange={change}
      >
        <Switch.Thumb />
      </Switch.Root>
    </label>
  );
}

function access(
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

const modes = ["全部只读", "快捷授权", "自定义"] as const;
type Mode = (typeof modes)[number];

function initialMode(client?: Client): Mode {
  if (!client) return "全部只读";
  // Missing flags are legacy, restricted grants, even with an empty key list.
  if (!client.all_conversations || client.tools || client.action_keyword)
    return "自定义";
  const { can_draft, can_group, can_members, can_attach, any_file } = client;
  if (can_draft && can_group && can_members && can_attach && any_file)
    return "快捷授权";
  if (!can_draft && !can_group && !can_members && !can_attach)
    return "全部只读";
  return "自定义";
}

function GrantEditor({
  client,
  clients,
  busy,
  save,
  cancel,
}: {
  client?: Client;
  clients: Client[];
  busy: boolean;
  save: (grant: Grant) => void;
  cancel: () => void;
}) {
  const [mode, setMode] = useState(() => initialMode(client));
  const custom = mode === "自定义";
  const quick = mode === "快捷授权";
  const [all, setAll] = useState(client?.all_conversations ?? false);
  const [unrestricted, setUnrestricted] = useState(client?.any_file ?? false);
  const allConversations = !custom || all;
  const peers = useSession((s) => (allConversations ? null : s.peers));
  const [name, rename] = useState(client?.name ?? "");
  const [days, setDays] = useState(String(client?.days ?? 7));
  const [customTools, changeTools] = useState<string[] | null>(
    client?.tools ?? null,
  );
  const tools = custom ? customTools : null;
  const [keyword, changeKeyword] = useState(client?.action_keyword ?? "");
  const actionKeyword = (supportsRule(tools) && keyword.trim()) || null;
  const invalidKeyword =
    actionKeyword !== null &&
    (Array.from(actionKeyword).length > 32 || /\p{Cc}/u.test(actionKeyword));
  const [expiry, changeExpiry] = useState<Expiry>(() => ({
    mode: client?.expires_at == null ? "permanent" : "custom",
    custom: client?.expires_at ?? null,
  }));
  const now = useExpiryClock([expiry.custom]);
  const [send, allowSend] = useState(client?.can_draft ?? false);
  const [group, allowGroup] = useState(client?.can_group ?? false);
  const [members, allowMembers] = useState(client?.can_members ?? false);
  const [attach, allowAttach] = useState(client?.can_attach ?? false);
  const canSend = custom ? send : quick;
  const canGroup = custom ? group : quick;
  const canMembers = custom ? members : quick;
  const canAttach = custom ? attach : quick;
  const anyFile = canAttach && (quick || unrestricted);
  const granted = access({
    can_draft: canSend,
    can_group: canGroup,
    can_members: canMembers,
    can_attach: canAttach,
    any_file: anyFile,
    tools,
    action_keyword: actionKeyword,
  });
  const [roots, setRoots] = useState(
    () => client?.roots?.map((r) => r.path) ?? [],
  );
  const [picking, pick] = useState(false);
  const [rootError, report] = useState("");
  const editingDisabled = busy || picking;
  async function addRoot() {
    if (editingDisabled || roots.length >= 8) return;
    pick(true);
    report("");
    try {
      const path = await invoke<string | null>("mcp_pick_root");
      if (!path) return;
      if (roots.some((p) => p.toLowerCase() === path.toLowerCase())) {
        report("该目录已添加。");
        return;
      }
      setRoots([...roots, path]);
    } catch (e) {
      report(String(e));
    } finally {
      pick(false);
    }
  }
  const [query, search] = useState("");
  const [pickedOnly, filter] = useState(false);
  const [shown, expand] = useState(60);
  const [keys, select] = useState(() => new Set(client?.keys));
  const people = useMemo(
    () =>
      peers
        ? Object.values(peers)
            .filter(eligible)
            .sort((a, b) =>
              displayName(a).localeCompare(displayName(b), "zh-CN"),
            )
        : [],
    [peers],
  );
  const q = query.trim().toLowerCase();
  const rows = people.filter(
    (p) =>
      (!pickedOnly || keys.has(p.key)) &&
      (!q ||
        [displayName(p), p.nick, p.group, p.addr, p.details?.category].some(
          (v) => v?.toLowerCase().includes(q),
        )),
  );
  const invalid = peers
    ? Array.from(keys).filter((k) => !peers[k] || !eligible(peers[k]))
    : [];
  const duplicate = clients.some(
    (c) =>
      c.id !== client?.id && c.name.toLowerCase() === name.trim().toLowerCase(),
  );
  const needsDirect =
    peers &&
    canSend &&
    ![...keys].some((k) => peers[k] && !peers[k].seat && eligible(peers[k]));
  const needsGroup =
    peers &&
    (canGroup || canMembers) &&
    ![...keys].some((k) => peers[k]?.seat && eligible(peers[k]));
  const valid =
    tools?.length !== 0 &&
    !invalidKeyword &&
    (expiry.mode !== "custom" || future(expiry.custom, now)) &&
    !needsDirect &&
    !needsGroup &&
    (!canAttach ||
      ((canSend || canGroup) &&
        (anyFile || (roots.length > 0 && roots.length <= 8)))) &&
    !!name.trim() &&
    !duplicate &&
    Number.isInteger(Number(days)) &&
    Number(days) >= 1 &&
    Number(days) <= 90 &&
    (allConversations ||
      (keys.size > 0 && keys.size <= 128 && !invalid.length));
  function toggle(k: string) {
    select((prev) => {
      const next = new Set(prev);
      if (next.has(k)) next.delete(k);
      else if (next.size < 128) next.add(k);
      return next;
    });
  }
  return (
    <form
      className="mcp-edit"
      onSubmit={(e) => {
        e.preventDefault();
        const expiresAt = deadline(expiry, Date.now());
        if (
          valid &&
          !editingDisabled &&
          (expiresAt === null || future(expiresAt, Date.now()))
        )
          save({
            id: client?.id ?? null,
            name: name.trim(),
            days: Number(days),
            allConversations,
            keys: allConversations ? [] : [...keys],
            canDraft: canSend,
            canGroup,
            canMembers,
            canAttach,
            anyFile,
            roots: canAttach && !anyFile ? roots : [],
            tools,
            expiresAt,
            actionKeyword,
          });
      }}
    >
      <div className="mcp-fields">
        <label>
          客户端名称
          <Input
            required
            maxLength={32}
            placeholder="例如 Codex"
            value={name}
            onChange={(e) => rename(e.target.value)}
          />
        </label>
        <label>
          最近天数
          <Input
            type="number"
            min={1}
            max={90}
            step={1}
            required
            value={days}
            onChange={(e) => setDays(e.target.value)}
          />
        </label>
      </div>
      {duplicate && (
        <p className="file-error" role="alert">
          客户端名称已存在，请换一个名称。
        </p>
      )}
      <div className="mcp-presets" role="group" aria-label="授权方式">
        {modes.map((item) => (
          <button
            type="button"
            key={item}
            disabled={editingDisabled}
            aria-pressed={mode === item}
            onClick={() => setMode(item)}
          >
            {mode === item && <Check size={15} aria-hidden />}
            {item}
          </button>
        ))}
      </div>
      {!custom && (
        <div
          className={quick ? "mcp-warning mcp-grant-summary" : "mcp-ready"}
          role="status"
        >
          {quick ? (
            <>
              <strong>仅用于可信客户端</strong>
              <p>
                可读全部会话和群成员，单聊、群聊可直发消息和本机文件，无需选择目录或逐条确认。
              </p>
            </>
          ) : (
            <p>仅可读取全部会话。</p>
          )}
          <p>包含今后新增的联系人和加入的群聊。</p>
          {client?.tools && (
            <p>此方案使用默认工具，保存后将替换自定义工具并清除待办关键词。</p>
          )}
        </div>
      )}
      <ExpiryEditor
        value={expiry}
        change={changeExpiry}
        now={now}
        disabled={editingDisabled}
      />
      {custom && (
        <>
          <div className="mcp-policy" role="group" aria-label="额外权限">
            <Permission
              label="允许直接发送单聊消息"
              enabled={canSend}
              disabled={editingDisabled}
              change={(value) => {
                allowSend(value);
                if (!value && !canGroup) allowAttach(false);
              }}
            />
            <Permission
              label="允许直接发送群聊消息"
              enabled={canGroup}
              disabled={editingDisabled}
              change={(value) => {
                allowGroup(value);
                if (!value && !canSend) allowAttach(false);
              }}
            />
            <Permission
              label="允许读取群成员"
              enabled={canMembers}
              disabled={editingDisabled}
              change={allowMembers}
            />
            <Permission
              label="允许直接发送附件"
              enabled={canAttach}
              disabled={editingDisabled || (!canSend && !canGroup)}
              change={allowAttach}
            />
            <p className="mcp-caption">
              群内 @ 需读取成员。发送附件需开启单聊或群聊直发。
            </p>
          </div>
          {canAttach && (
            <div className="mcp-policy mcp-scope">
              <Permission
                label="不限制附件目录"
                enabled={anyFile}
                change={setUnrestricted}
                disabled={editingDisabled}
              />
              {anyFile && (
                <p className="mcp-caption">
                  仅限可信客户端，可按路径直发本机文件。
                </p>
              )}
            </div>
          )}
          {canAttach && !anyFile && (
            <div className="mcp-roots">
              <div className="mcp-row">
                <strong>授权目录 · {roots.length}/8</strong>
                <Button
                  type="button"
                  size="sm"
                  variant="outline"
                  disabled={editingDisabled || roots.length >= 8}
                  onClick={() => void addRoot()}
                >
                  <FolderOpen />
                  添加目录
                </Button>
              </div>
              <p className="mcp-caption">
                客户端可查看目录名并直接发送其中的图片和文件。请选择本地磁盘或移动盘上的子目录，避开含敏感资料的目录。
              </p>
              {roots.map((path) => (
                <div className="mcp-root" key={path}>
                  <bdi>{path}</bdi>
                  <Button
                    type="button"
                    variant="ghost"
                    size="icon-sm"
                    aria-label={"移除目录 " + path}
                    disabled={editingDisabled}
                    onClick={() => {
                      setRoots(roots.filter((item) => item !== path));
                      report("");
                    }}
                  >
                    <X />
                  </Button>
                </div>
              ))}
              {rootError && (
                <p role="alert" className="file-error">
                  {rootError}
                </p>
              )}
            </div>
          )}
          {client?.tools?.length === 0 && tools?.length === 0 && (
            <p className="mcp-caption">
              旧授权中的工具已移除，请重新选择工具。开启直发还需勾选对应的发送权限。
            </p>
          )}
          {((canSend && !granted.direct) ||
            (canGroup && !granted.group) ||
            (canAttach && !granted.attachment)) && (
            <p className="mcp-caption" role="status">
              部分发送权限缺少对应工具，请检查下方的工具权限。
            </p>
          )}
          <ToolPicker
            tools={tools}
            change={(next) => {
              changeTools(next);
              if (!supportsRule(next)) changeKeyword("");
            }}
            disabled={editingDisabled}
          />
          {supportsRule(tools) && (
            <div className="mcp-keyword">
              <label htmlFor="mcp-keyword">待办关键词（选填）</label>
              <Input
                id="mcp-keyword"
                disabled={editingDisabled}
                value={keyword}
                aria-invalid={invalidKeyword}
                onChange={(e) => changeKeyword(e.target.value)}
                placeholder="输入 1–32 字，留空关闭规则"
              />
              {invalidKeyword && (
                <p role="alert" className="file-error">
                  关键词最多 32 字，请移除控制字符。
                </p>
              )}
              <p className="mcp-caption">
                解锁时收到匹配的新文字消息，用前 200 字直接创建待办。
              </p>
            </div>
          )}
          <div className="mcp-policy mcp-scope">
            <Permission
              label="允许访问全部会话"
              enabled={allConversations}
              change={setAll}
              disabled={editingDisabled}
            />
            {allConversations && (
              <p className="mcp-caption">
                包含现有和今后新增的联系人及加入的群聊。
              </p>
            )}
          </div>
          {!allConversations && (
            <>
              {needsDirect && (
                <p className="mcp-warning" role="alert">
                  允许直接发送单聊消息时，请至少选择一个单聊联系人。
                </p>
              )}
              {needsGroup && (
                <p className="mcp-warning" role="alert">
                  使用群聊权限时，请至少选择一个已加入的群聊。
                </p>
              )}
              <div className="mcp-row">
                <strong>授权会话</strong>
                <button
                  type="button"
                  className="mcp-picked"
                  aria-pressed={pickedOnly}
                  onClick={() => {
                    filter((v) => !v);
                    expand(60);
                    search("");
                  }}
                >
                  {pickedOnly ? "显示全部" : "查看已选"} · {keys.size}/128
                </button>
              </div>
              {invalid.length > 0 && (
                <div className="mcp-warning" role="alert">
                  {invalid.length} 个已选会话已不可用或身份有变化。
                  <button
                    type="button"
                    className="underline"
                    onClick={() =>
                      select(
                        new Set(
                          [...keys].filter((key) => !invalid.includes(key)),
                        ),
                      )
                    }
                  >
                    移除这些会话
                  </button>
                </div>
              )}
              <Input
                type="search"
                aria-label="搜索授权会话"
                placeholder="搜索联系人、部门、IP 或群聊"
                onKeyDown={(e) => {
                  if (e.key === "Enter" && !e.nativeEvent.isComposing)
                    e.preventDefault();
                }}
                value={query}
                onChange={(e) => {
                  search(e.target.value);
                  expand(60);
                }}
              />
              <div className="mcp-picker" role="group" aria-label="授权会话">
                {rows.slice(0, shown).map((p) => (
                  <label key={p.key}>
                    <input
                      type="checkbox"
                      checked={keys.has(p.key)}
                      disabled={busy || (!keys.has(p.key) && keys.size >= 128)}
                      onChange={() => toggle(p.key)}
                    />
                    {p.seat ? (
                      <UsersRound size={16} />
                    ) : (
                      <MessageSquareText size={16} />
                    )}
                    <span className="min-w-0">
                      <b className="block truncate">{displayName(p)}</b>
                      <small className="block truncate">
                        {p.seat
                          ? groupType(p.seat) +
                            " · " +
                            p.seat.room.members.filter((m) => m.joined).length +
                            " 人"
                          : [
                              p.details?.alias && p.nick,
                              p.group,
                              p.addr.split(":")[0],
                            ]
                              .filter(Boolean)
                              .join(" · ")}
                      </small>
                    </span>
                    {!p.seat && <small>{p.online ? "在线" : "离线"}</small>}
                  </label>
                ))}
                {!rows.length && (
                  <p className="mcp-empty">
                    {pickedOnly
                      ? "没有匹配的已选会话"
                      : "暂无匹配的联系人或已加入的群聊"}
                  </p>
                )}
                {rows.length > shown && (
                  <Button
                    type="button"
                    variant="ghost"
                    className="w-full"
                    onClick={() => expand((n) => n + 60)}
                  >
                    显示更多
                  </Button>
                )}
              </div>
            </>
          )}
          {(granted.direct || granted.group || granted.action) && (
            <div className="mcp-warning mcp-grant-summary" role="status">
              <strong>{granted.summary}</strong>
              {(granted.direct || granted.group) && (
                <p>
                  可在授权范围内直接发送
                  {granted.attachment ? "消息和附件" : "消息"}，无需逐条确认。
                </p>
              )}
              {granted.action && <p>客户端可直接创建本机待办。</p>}
            </div>
          )}
        </>
      )}
      <p className="mcp-caption">可查最近 1–90 天，结果可能发送给云端模型。</p>
      <div className="mcp-actions">
        <Button
          type="button"
          variant="outline"
          disabled={busy}
          onClick={cancel}
        >
          取消
        </Button>
        <Button type="submit" disabled={editingDisabled || !valid}>
          {client ? "保存授权" : "授权并生成配置"}
        </Button>
      </div>
    </form>
  );
}

function Confirmation({
  children,
  busy,
  cancel,
  submit,
  label,
}: {
  children: ReactNode;
  busy: boolean;
  cancel: () => void;
  submit: () => void;
  label: string;
}) {
  return (
    <>
      <div className="mcp-warning">{children}</div>
      <div className="mcp-actions">
        <Button variant="outline" disabled={busy} onClick={cancel}>
          取消
        </Button>
        <Button variant="destructive" disabled={busy} onClick={submit}>
          {label}
        </Button>
      </div>
    </>
  );
}

const tabs = ["授权客户端", "调用记录", "消息定位", "配置检查"];
const writes = new Set([
  "send_message",
  "send_group_message",
  "send_reply",
  "send_attachment",
  "retry_send",
  "create_action",
]);
function stamp(ms: number) {
  return new Date(ms).toLocaleString("zh-CN", { hour12: false });
}
function expired(c: Client, now: number) {
  return c.expires_at != null && c.expires_at <= now;
}
const diagnostics: Record<string, string> = {
  "授权已变化、过期或应用锁定": "请先解锁 uTalk，再核对客户端授权和有效期。",
  读取本机记录失败: "请在 uTalk 中确认记录仍可读取，再重试。",
  工具未授权: "请在「编辑授权 → 工具权限」中核对这个工具。",
  请求超时: "请稍后重试，并检查客户端连接状态。",
  文件或目录校验失败: "请核对文件路径、附件权限，并确认文件未被移动或修改。",
  参数或访问范围不符: "请核对调用参数、授权会话和可查询的最近天数。",
};

function Audit({ status }: { status: Status }) {
  const { logs, clients } = status;
  const [name, select] = useState("");
  const [errorsOnly, filter] = useState(false);
  const names = new Set([...clients, ...logs].map((item) => item.name));
  const active = name && names.has(name) ? name : "";
  const calls = logs.filter((item) => !active || item.name === active);
  const failures = calls.filter((item) => !item.ok);
  const durations = calls.flatMap((item) =>
    item.elapsed_ms != null && item.tool !== "wait_for_events"
      ? [item.elapsed_ms]
      : [],
  );
  const shown = errorsOnly ? failures : calls;
  return (
    <>
      <p className="mcp-caption">
        本次启动后最近 100 次调用，不含正文。平均耗时不含长轮询。
      </p>
      <div className="mcp-audit-filter">
        <Select
          aria-label="筛选调用客户端"
          value={active}
          onChange={(e) => select(e.target.value)}
        >
          <option value="">全部客户端</option>
          {Array.from(names).map((client) => (
            <option key={client} value={client}>
              {client}
            </option>
          ))}
        </Select>
        <label>
          <input
            type="checkbox"
            checked={errorsOnly}
            onChange={(e) => filter(e.target.checked)}
          />
          仅看异常
        </label>
      </div>
      <dl className="mcp-audit-stats">
        <div>
          <dt>调用次数</dt>
          <dd>{calls.length}</dd>
        </div>
        <div>
          <dt>异常次数</dt>
          <dd className={failures.length ? "text-destructive" : ""}>
            {failures.length}
          </dd>
        </div>
        <div>
          <dt>平均耗时</dt>
          <dd>
            {durations.length
              ? Math.round(
                  durations.reduce((a, b) => a + b, 0) / durations.length,
                ) + " ms"
              : "—"}
          </dd>
        </div>
      </dl>
      <div className="mcp-list mcp-audit-rows">
        {!shown.length && (
          <p className="mcp-empty">
            {errorsOnly ? "暂无异常记录" : "暂无调用记录"}
          </p>
        )}
        {shown.map((item, i) => (
          <div key={i} className="mcp-row">
            <div className="min-w-0">
              <b>
                {item.name} · {toolNames[item.tool] ?? item.tool}
              </b>
              <small className="block">
                {stamp(item.at)}
                {item.elapsed_ms != null && " · " + item.elapsed_ms + " ms"}
              </small>
              {!item.ok && item.error && (
                <>
                  <p className="text-destructive">{item.error}</p>
                  {diagnostics[item.error] && (
                    <small>{diagnostics[item.error]}</small>
                  )}
                </>
              )}
            </div>
            <span className={item.ok ? "text-primary" : "text-destructive"}>
              {!item.ok
                ? "未通过"
                : writes.has(item.tool)
                  ? "调用成功"
                  : "返回 " + item.count + " 条"}
            </span>
          </div>
        ))}
      </div>
    </>
  );
}

function ConfigurationCheck({ status, now }: { status: Status; now: number }) {
  const active = status.clients.filter(
    (c) => status.enabled && c.connected && !expired(c, now),
  );
  const ended = status.clients.filter((c) => expired(c, now));
  return (
    <>
      <dl className="mcp-checks">
        <div>
          <dt>本机桥接程序</dt>
          <dd>{status.available ? "可用" : "不可用"}</dd>
        </div>
        <div>
          <dt>服务状态</dt>
          <dd>
            {status.warning
              ? "请检查启动提示"
              : status.enabled
                ? "已开启"
                : "已关闭"}
          </dd>
        </div>
        <div>
          <dt>客户端连接</dt>
          <dd>
            {active.length} / {status.clients.length} 已连接
          </dd>
        </div>
        <div>
          <dt>程序路径</dt>
          <dd>
            <code>{status.path || "无法获取"}</code>
          </dd>
        </div>
      </dl>
      {!!ended.length && (
        <p className="mcp-warning">
          「{ended.map((c) => c.name).join("、")}
          」的授权已到期。请在「编辑授权」中更新有效期。
        </p>
      )}
      <p className="mcp-caption">
        {!status.available
          ? "请将 utalk-mcp.exe 与桌面程序放在同一目录。"
          : !status.enabled
            ? "启用本机 MCP 服务后再尝试连接。"
            : !status.clients.length
              ? "请添加受信任的客户端并复制配置。"
              : ended.length === status.clients.length
                ? "请先更新授权，再尝试连接。"
                : !active.length
                  ? "请核对客户端的启动路径，发起一次工具调用后刷新。"
                  : "当前已验证的连接来自 " +
                    active.map((c) => c.name).join("、") +
                    "。"}
      </p>
    </>
  );
}

export default function McpPanel({
  back,
  locate,
}: {
  back: () => void;
  locate: (key: string, id: number) => void;
}) {
  const [status, setStatus] = useState<Status>();
  const now = useExpiryClock(status?.clients.map((c) => c.expires_at) ?? []);
  const [view, navigate] = useState<View>({ page: "main" });
  const [tab, select] = useState(0);
  const [reference, setReference] = useState("");
  const [busy, wait] = useState(false);
  const [error, fail] = useState("");
  const [note, notify] = useState("");
  useEffect(() => {
    if (!isTauri()) return;
    let alive = true;
    wait(true);
    void invoke<Status>("mcp_status")
      .then((s) => {
        if (alive) setStatus(s);
      })
      .catch((e) => {
        if (alive) fail(String(e));
      })
      .finally(() => {
        if (alive) wait(false);
      });
    return () => {
      alive = false;
    };
  }, []);
  function go(next: View = { page: "main" }, message = "") {
    fail("");
    notify(message);
    navigate(next);
  }
  async function run(work: () => Promise<void>) {
    if (busy) return;
    wait(true);
    fail("");
    notify("");
    try {
      await work();
    } catch (e) {
      fail(String(e));
    } finally {
      wait(false);
    }
  }
  async function refresh() {
    setStatus(await invoke<Status>("mcp_status"));
  }
  function copyConfig(codex: boolean) {
    if (view.page !== "copy") return;
    void run(async () => {
      const payload = codex ? codexToml(view.config) : view.config;
      try {
        await navigator.clipboard.writeText(payload);
      } catch {
        throw Error("复制失败，请检查剪贴板权限后重试。");
      }
      go(
        undefined,
        codex
          ? "Codex 配置已复制，请粘贴到个人 ~/.codex/config.toml，已有同名段时请替换。"
          : "JSON 配置已复制，请粘贴到受信任的客户端并妥善保管。",
      );
    });
  }
  async function commit(
    cmd: "mcp_grant" | "mcp_reset",
    args: Grant | { id: string },
    name: string,
  ) {
    const { config } = await invoke<{ config: string | null }>(cmd, args);
    if (config) go({ page: "copy", name, config });
    else go(undefined, "授权已更新");
    await refresh();
  }
  const main = view.page === "main";
  const title = main
    ? "AI 与 MCP"
    : view.page === "edit"
      ? view.client
        ? "编辑授权"
        : "新增客户端"
      : view.page === "copy"
        ? "客户端配置"
        : view.page === "reset"
          ? "重置密钥"
          : "撤销授权";
  return (
    <>
      <DialogHeader>
        <DialogTitle className="flex items-center gap-2">
          <Button
            variant="ghost"
            size="icon-sm"
            disabled={busy}
            aria-label={main ? "返回设置" : "返回 MCP 设置"}
            onClick={() => (main ? back() : go())}
          >
            <ArrowLeft />
          </Button>
          {title}
          {main && isTauri() && (
            <Button
              variant="ghost"
              size="icon-sm"
              title="刷新"
              disabled={busy}
              aria-label="刷新 MCP 状态"
              onClick={() => void run(refresh)}
            >
              <RefreshCw />
            </Button>
          )}
        </DialogTitle>
        <DialogDescription className="sr-only">
          管理本机 AI 客户端的会话访问、发送权限、调用记录和消息引用。
        </DialogDescription>
      </DialogHeader>
      {!isTauri() ? (
        <p>请在桌面应用中管理 MCP。</p>
      ) : !status ? (
        !error && <p role="status">正在读取服务状态…</p>
      ) : view.page === "edit" ? (
        <GrantEditor
          client={view.client}
          clients={status.clients}
          busy={busy}
          save={(grant) =>
            void run(() => commit("mcp_grant", grant, grant.name))
          }
          cancel={() => go()}
        />
      ) : view.page === "copy" ? (
        <>
          <div className="mcp-ready">
            <KeyRound size={20} />
            <b>{view.name} 的配置已生成</b>
            <p>
              配置包含访问密钥，仅可复制一种格式。请只粘贴到受信任的客户端，切勿提交到代码仓库或发给聊天助手。离开后需重置密钥才能重新获取。
            </p>
          </div>
          <p className="mcp-caption">
            使用 Codex 时，请将 TOML 粘贴到个人{" "}
            <code>~/.codex/config.toml</code>。重置密钥后请替换同名配置段。
          </p>
          <div className="mcp-actions mcp-copy">
            <Button variant="outline" disabled={busy} onClick={() => go()}>
              暂不复制
            </Button>
            <Button
              variant="outline"
              disabled={busy}
              onClick={() => copyConfig(false)}
            >
              <Copy />
              复制通用 JSON
            </Button>
            <Button disabled={busy} onClick={() => copyConfig(true)}>
              <Copy />
              复制 Codex TOML
            </Button>
          </div>
        </>
      ) : view.page === "reset" || view.page === "revoke" ? (
        <Confirmation
          busy={busy}
          cancel={() => go()}
          label={view.page === "reset" ? "确认重置" : "确认撤销"}
          submit={() =>
            void run(async () => {
              if (view.page === "reset")
                await commit(
                  "mcp_reset",
                  { id: view.client.id },
                  view.client.name,
                );
              else {
                await invoke("mcp_revoke", { id: view.client.id });
                go(undefined, "授权已撤销");
                await refresh();
              }
            })
          }
        >
          {view.page === "reset" ? (
            <>
              「{view.client.name}
              」的旧密钥将立即失效。请使用新配置，授权范围和有效期保持不变。
            </>
          ) : (
            <>
              撤销后「{view.client.name}
              」无法继续查询。已提供给客户端的内容无法收回。
            </>
          )}
        </Confirmation>
      ) : (
        <>
          <div className="mcp-service">
            <PlugZap size={22} />
            <div>
              <label htmlFor="mcp-switch">本机 MCP 服务</label>
              <p>
                {status.enabled
                  ? "已开启 · 按需连接，锁定后暂停"
                  : "已关闭 · 暂停所有客户端访问"}
              </p>
            </div>
            <Switch.Root
              className="setting-switch"
              id="mcp-switch"
              aria-label="本机 MCP 服务"
              checked={status.enabled}
              disabled={busy || (!status.available && !status.enabled)}
              onCheckedChange={(enabled) =>
                void run(async () => {
                  await invoke("mcp_toggle", { enabled });
                  await refresh();
                })
              }
            >
              <Switch.Thumb />
            </Switch.Root>
          </div>
          {!status.available && (
            <p role="alert" className="mcp-warning">
              找不到可用的 MCP 程序。请检查安装路径 <code>{status.path}</code>。
            </p>
          )}
          {status.warning && (
            <p className="mcp-warning" role="alert">
              {status.warning}
            </p>
          )}
          <div className="mcp-privacy">
            <ShieldCheck size={17} />
            <p>新客户端默认只读。查询结果可能发送给云端模型。</p>
          </div>
          <div className="security-tabs" role="group" aria-label="MCP 管理">
            {tabs.map((label, i) => (
              <button
                key={label}
                disabled={busy}
                aria-pressed={tab === i}
                onClick={() => {
                  select(i);
                  go();
                }}
              >
                {label}
              </button>
            ))}
          </div>
          {tab === 0 ? (
            <>
              <div className="mcp-row">
                <strong>客户端 · {status.clients.length}</strong>
                <Button
                  size="sm"
                  disabled={busy || !status.enabled || !status.available}
                  onClick={() => go({ page: "edit" })}
                >
                  <Plus />
                  新增客户端
                </Button>
              </div>
              <div className="mcp-list">
                {!status.clients.length && (
                  <p className="mcp-empty">
                    {status.enabled ? "暂无客户端" : "开启服务后可添加客户端"}
                  </p>
                )}
                {status.clients.map((c) => (
                  <div key={c.id} className="mcp-client">
                    <div className="mcp-row">
                      <b>{c.name}</b>
                      {expired(c, now) ? (
                        <span className="text-destructive">授权已到期</span>
                      ) : (
                        c.connected &&
                        status.enabled && (
                          <span className="mcp-active">
                            <Check size={14} />
                            已连接
                          </span>
                        )
                      )}
                    </div>
                    <p>
                      {c.all_conversations
                        ? "全部会话"
                        : c.keys.length + " 个会话"}{" "}
                      · 最近 {c.days} 天 · {access(c).summary}
                    </p>
                    <small className="block">
                      {c.tools ? "自定义工具" : "默认工具"}{" "}
                      {allowedTools(c.tools).length}/{totalTools} ·{" "}
                      {c.expires_at == null
                        ? "永久有效"
                        : stamp(c.expires_at) + " 到期"}
                    </small>
                    <small>
                      {c.last_used
                        ? "上次调用 " + stamp(c.last_used)
                        : "尚未调用"}
                    </small>
                    <div className="mcp-actions">
                      <Button
                        size="sm"
                        variant="outline"
                        disabled={busy || !status.enabled}
                        onClick={() => go({ page: "edit", client: c })}
                      >
                        编辑授权
                      </Button>
                      <Button
                        size="sm"
                        variant="outline"
                        disabled={busy || !status.enabled || !status.available}
                        onClick={() => go({ page: "reset", client: c })}
                      >
                        重置密钥
                      </Button>
                      <Button
                        size="sm"
                        variant="destructive"
                        disabled={busy}
                        onClick={() => go({ page: "revoke", client: c })}
                      >
                        撤销授权
                      </Button>
                    </div>
                  </div>
                ))}
              </div>
            </>
          ) : tab === 1 ? (
            <>
              <McpSends />
              <Audit status={status} />
            </>
          ) : tab === 3 ? (
            <ConfigurationCheck status={status} now={now} />
          ) : (
            <form
              className="mcp-lookup"
              onSubmit={(e) => {
                e.preventDefault();
                if (!reference.trim()) return;
                void run(async () => {
                  const { key, id } = await invoke<{ key: string; id: number }>(
                    "mcp_locate",
                    { reference: reference.trim() },
                  );
                  locate(key, id);
                });
              }}
            >
              <label>
                消息引用
                <Input
                  required
                  maxLength={512}
                  placeholder="粘贴 MCP 查询结果中的 reference"
                  value={reference}
                  onChange={(e) => {
                    fail("");
                    setReference(e.target.value);
                  }}
                />
              </label>
              <Button type="submit" disabled={busy || !reference.trim()}>
                <Search />
                定位原消息
              </Button>
            </form>
          )}
        </>
      )}
      {error && (
        <p className="file-error wrap-anywhere" role="alert">
          {error}
        </p>
      )}
      {note && (
        <p className="mcp-ready" role="status">
          {note}
        </p>
      )}
    </>
  );
}
