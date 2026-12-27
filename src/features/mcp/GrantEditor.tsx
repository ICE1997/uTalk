import { useState } from "react";
import { Switch } from "@base-ui/react/switch";
import { Check } from "lucide-react";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { GrantRoots } from "./GrantRoots";
import type { Client, Grant } from "@/types/mcp";
import { useSession } from "@/stores/session";
import {
  access,
  buildGrant,
  initialMode,
  modes,
  validateGrant,
} from "./grantPolicy";
import { future, useExpiryClock } from "./mcpDates";
import {
  deadline,
  ExpiryEditor,
  supportsRule,
  ToolPicker,
  type Expiry,
} from "./McpTools";
import { GrantConversations } from "./GrantConversations";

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

export function GrantEditor({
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
  const [name, rename] = useState(client?.name ?? "");
  const [days, setDays] = useState(String(client?.days ?? 7));
  const [customTools, changeTools] = useState<string[] | null>(
    client?.tools ?? null,
  );
  const [keyword, changeKeyword] = useState(client?.action_keyword ?? "");
  const [expiry, changeExpiry] = useState<Expiry>(() => ({
    mode: client?.expires_at == null ? "permanent" : "custom",
    custom: client?.expires_at ?? null,
  }));
  const now = useExpiryClock([expiry.custom]);
  const [send, allowSend] = useState(client?.can_draft ?? false);
  const [group, allowGroup] = useState(client?.can_group ?? false);
  const [members, allowMembers] = useState(client?.can_members ?? false);
  const [attach, allowAttach] = useState(client?.can_attach ?? false);
  const [roots, setRoots] = useState(
    () => client?.roots?.map((r) => r.path) ?? [],
  );
  const [picking, pick] = useState(false);
  const editingDisabled = busy || picking;
  const [keys, select] = useState(() => new Set(client?.keys));

  const grant = buildGrant({
    id: client?.id ?? null,
    mode,
    name,
    days,
    all,
    keys,
    send,
    group,
    members,
    attach,
    unrestricted,
    roots,
    customTools,
    keyword,
  });
  const {
    allConversations,
    canDraft: canSend,
    canGroup,
    canMembers,
    canAttach,
    anyFile,
    tools,
    actionKeyword,
  } = grant;
  const peers = useSession((s) => (allConversations ? null : s.peers));

  const { valid, duplicate, invalidKeyword, invalid, needsDirect, needsGroup } =
    validateGrant(grant, clients, peers, expiry, now);
  const granted = access({
    can_draft: canSend,
    can_group: canGroup,
    can_members: canMembers,
    can_attach: canAttach,
    any_file: anyFile,
    tools,
    action_keyword: actionKeyword,
  });

  return (
    <form
      className="mcp-edit"
      onSubmit={(e) => {
        e.preventDefault();

        // 相对有效期从提交时间开始计算，同时复查编辑期间可能已过期的指定时间。
        const expiresAt = deadline(expiry, Date.now());
        if (
          valid &&
          !editingDisabled &&
          (expiresAt === null || future(expiresAt, Date.now()))
        )
          save({ ...grant, expiresAt });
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
        </>
      )}
      <GrantRoots
        visible={custom && canAttach && !anyFile}
        roots={roots}
        setRoots={setRoots}
        editingDisabled={editingDisabled}
        setPicking={pick}
      />
      {custom && (
        <>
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
        </>
      )}
      <GrantConversations
        peers={peers}
        keys={keys}
        select={select}
        busy={busy}
        invalid={invalid}
        needsDirect={needsDirect}
        needsGroup={needsGroup}
      />
      {custom && (granted.direct || granted.group || granted.action) && (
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
