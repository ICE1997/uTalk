import { useEffect, useState, useMemo, type ReactNode } from "react";
import { invoke, isTauri } from "@tauri-apps/api/core";
import { Switch } from "@base-ui/react/switch";
import {
  ArrowLeft,
  Check,
  ClipboardCheck,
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
import "./mcp.css";

type Client = {
  id: string;
  name: string;
  keys: string[];
  days: number;
  connected: boolean;
  can_draft: boolean;
  can_group: boolean;
  can_members: boolean;
  can_attach: boolean;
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
  canDraft: boolean;
  canGroup: boolean;
  canMembers: boolean;
  canAttach: boolean;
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

function permissions(client: Client) {
  return (
    [
      client.can_draft && "单聊草稿",
      client.can_group && "群聊草稿",
      client.can_members && "群成员读取",
      client.can_attach && "附件草稿",
    ]
      .filter(Boolean)
      .join("、") || "只读"
  );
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
  const peers = useSession((s) => s.peers);
  const [name, rename] = useState(client?.name ?? "");
  const [days, setDays] = useState(String(client?.days ?? 7));
  const [canDraft, allowDraft] = useState(client?.can_draft ?? false);
  const [canGroup, allowGroup] = useState(client?.can_group ?? false);
  const [canMembers, allowMembers] = useState(client?.can_members ?? false);
  const [canAttach, allowAttach] = useState(client?.can_attach ?? false);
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
      Object.values(peers)
        .filter(eligible)
        .sort((a, b) => displayName(a).localeCompare(displayName(b), "zh-CN")),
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
  const invalid = Array.from(keys).filter(
    (k) => !peers[k] || !eligible(peers[k]),
  );
  const duplicate = clients.some(
    (c) =>
      c.id !== client?.id && c.name.toLowerCase() === name.trim().toLowerCase(),
  );
  const needsDirect =
    canDraft &&
    ![...keys].some((k) => peers[k] && !peers[k].seat && eligible(peers[k]));
  const needsGroup =
    (canGroup || canMembers) &&
    ![...keys].some((k) => peers[k]?.seat && eligible(peers[k]));
  const valid =
    !needsDirect &&
    !needsGroup &&
    (!canAttach ||
      ((canDraft || canGroup) && roots.length > 0 && roots.length <= 8)) &&
    !!name.trim() &&
    !duplicate &&
    Number.isInteger(Number(days)) &&
    Number(days) >= 1 &&
    Number(days) <= 90 &&
    keys.size > 0 &&
    keys.size <= 128 &&
    !invalid.length;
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
        if (valid && !editingDisabled)
          save({
            id: client?.id ?? null,
            name: name.trim(),
            days: Number(days),
            keys: [...keys],
            canDraft,
            canGroup,
            canMembers,
            canAttach,
            roots: canAttach ? roots : [],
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
      <p className="mcp-caption">
        每次查询可读取最近 1–90 天内的记录，包含授权后收到的新消息。AI
        客户端可能会将查询结果发送给云端模型。
      </p>
      <div className="mcp-policy" role="group" aria-label="额外权限">
        <Permission
          label="允许提交单聊草稿"
          enabled={canDraft}
          disabled={editingDisabled}
          change={(value) => {
            allowDraft(value);
            if (!value && !canGroup) allowAttach(false);
          }}
        />
        <Permission
          label="允许提交群聊草稿"
          enabled={canGroup}
          disabled={editingDisabled}
          change={(value) => {
            allowGroup(value);
            if (!value && !canDraft) allowAttach(false);
          }}
        />
        <Permission
          label="允许读取群成员"
          enabled={canMembers}
          disabled={editingDisabled}
          change={allowMembers}
        />
        <Permission
          label="允许提交附件草稿"
          enabled={canAttach}
          disabled={editingDisabled || (!canDraft && !canGroup)}
          change={allowAttach}
        />
        <p className="mcp-caption">
          单聊限在线的 uTalk 安全连接和内网通原生会话。群聊中 @
          成员需要读取群成员。先允许提交单聊或群聊草稿，才能开启附件。每条草稿都需你确认发送。
        </p>
      </div>
      {canAttach && (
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
            请选择本地磁盘或移动盘上的共享子目录。客户端可查看目录名并提交其中的图片和文件。请避开含敏感资料的目录。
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
      {needsDirect && (
        <p className="mcp-warning" role="alert">
          允许提交草稿时，请至少选择一个单聊联系人。
        </p>
      )}
      {needsGroup && (
        <p className="mcp-warning" role="alert">
          使用群聊权限时，请至少选择一个已加入的群聊。
        </p>
      )}
      <div className="mcp-row">
        <strong>允许读取的会话</strong>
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
              select(new Set([...keys].filter((key) => !invalid.includes(key))))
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
                  : [p.details?.alias && p.nick, p.group, p.addr.split(":")[0]]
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
const tools: Record<string, string> = {
  list_contacts: "联系人",
  list_conversations: "会话列表",
  search_messages: "搜索消息",
  get_messages: "读取消息",
  list_transfers: "传输状态",
  list_unread: "未读消息",
  draft_message: "创建草稿",
  draft_reply: "创建回复草稿",
  list_group_members: "读取群成员",
  draft_group_message: "创建群聊草稿",
  list_attachment_roots: "读取授权目录",
  draft_attachment: "创建附件草稿",
  get_draft_status: "草稿状态",
  list_drafts: "草稿列表",
  cancel_draft: "取消草稿",
};
function stamp(ms: number) {
  return new Date(ms).toLocaleString("zh-CN", { hour12: false });
}
function Audit({ logs }: { logs: Status["logs"] }) {
  return (
    <>
      <p className="mcp-caption">
        保留本次启动后最近 100 条调用记录，不记录消息正文。
      </p>
      <div className="mcp-list">
        {!logs.length && <p className="mcp-empty">暂无调用记录</p>}
        {logs.map((item, i) => (
          <div key={i} className="mcp-row">
            <div className="min-w-0">
              <b>
                {item.name} · {tools[item.tool] ?? item.tool}
              </b>
              <small className="block">{stamp(item.at)}</small>
            </div>
            <span className={item.ok ? "text-primary" : "text-destructive"}>
              {item.ok ? "返回 " + item.count + " 条" : "未通过"}
            </span>
          </div>
        ))}
      </div>
    </>
  );
}

function ConfigurationCheck({ status }: { status: Status }) {
  const active = status.clients.filter((c) => status.enabled && c.connected);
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
      <p className="mcp-caption">
        {!status.available
          ? "请将 utalk-mcp.exe 与桌面程序放在同一目录。"
          : !status.enabled
            ? "启用本机 MCP 服务后再尝试连接。"
            : !status.clients.length
              ? "请添加受信任的客户端并复制配置。"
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
  review,
  pending,
}: {
  back: () => void;
  locate: (key: string, id: number) => void;
  review: () => void;
  pending: number;
}) {
  const [status, setStatus] = useState<Status>();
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
          管理本机 AI 客户端的会话访问、草稿审批、调用记录和消息引用。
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
              」的旧密钥将立即失效。请用新配置重新连接，授权范围保持不变。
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
            <p>
              默认仅允许读取已授权的联系人、消息和传输状态。AI
              客户端可能会将查询结果发送给云端模型。
            </p>
          </div>
          <Button
            variant="outline"
            className="mcp-review"
            disabled={busy}
            onClick={review}
          >
            <ClipboardCheck />
            AI 草稿审批<span className="ml-auto">{pending} 条待审</span>
          </Button>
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
                    {status.enabled
                      ? "添加客户端并选择允许读取的会话。"
                      : "开启后可为每个客户端单独授权。"}
                  </p>
                )}
                {status.clients.map((c) => (
                  <div key={c.id} className="mcp-client">
                    <div className="mcp-row">
                      <b>{c.name}</b>
                      {c.connected && status.enabled && (
                        <span className="mcp-active">
                          <Check size={14} />
                          已连接
                        </span>
                      )}
                    </div>
                    <p>
                      {c.keys.length} 个会话 · 最近 {c.days} 天 ·{" "}
                      {permissions(c)}
                    </p>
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
              {status.enabled && status.clients.length > 0 && (
                <p className="mcp-caption">
                  「已连接」表示本次启动后通过验证的本机桥接进程仍在运行。点击标题旁的刷新按钮可更新状态。
                </p>
              )}
            </>
          ) : tab === 1 ? (
            <Audit logs={status.logs} />
          ) : tab === 3 ? (
            <ConfigurationCheck status={status} />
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
