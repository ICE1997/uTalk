import { type Dispatch, type SetStateAction, useMemo, useState } from "react";
import { MessageSquareText, UsersRound } from "lucide-react";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { displayName } from "@/stores/session";
import type { Contact } from "@/types/session";
import { groupType } from "@/features/groups/rooms";
import { eligible } from "./grantPolicy";

export function GrantConversations({
  peers,
  keys,
  select,
  busy,
  invalid,
  needsDirect,
  needsGroup,
}: {
  peers: Record<string, Contact> | null;
  keys: Set<string>;
  select: Dispatch<SetStateAction<Set<string>>>;
  busy: boolean;
  invalid: string[];
  needsDirect: boolean;
  needsGroup: boolean;
}) {
  const [query, search] = useState("");
  const [pickedOnly, filter] = useState(false);
  const [shown, expand] = useState(60);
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

  // 切换成全部会话时保留搜索和分页，下次返回自定义授权可继续选择。
  if (!peers) return null;
  const q = query.trim().toLowerCase();
  const rows = people.filter(
    (p) =>
      (!pickedOnly || keys.has(p.key)) &&
      (!q ||
        [displayName(p), p.nick, p.group, p.addr, p.details?.category].some(
          (v) => v?.toLowerCase().includes(q),
        )),
  );
  function toggle(k: string) {
    select((prev) => {
      const next = new Set(prev);
      if (next.has(k)) next.delete(k);
      else if (next.size < 128) next.add(k);
      return next;
    });
  }
  return (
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
    </>
  );
}
