import { Check, Plus } from "lucide-react";
import { Button } from "@/components/ui/button";
import type { Client, Status } from "@/types/mcp";
import { allowedTools, totalTools } from "./McpTools";
import { access, expired, stamp } from "./grantPolicy";

export type ClientAction =
  | { page: "edit"; client?: Client }
  | { page: "reset" | "revoke"; client: Client };

export function McpClients({
  status,
  now,
  busy,
  go,
}: {
  status: Status;
  now: number;
  busy: boolean;
  go: (action: ClientAction) => void;
}) {
  return (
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
              {c.all_conversations ? "全部会话" : c.keys.length + " 个会话"} ·
              最近 {c.days} 天 · {access(c).summary}
            </p>
            <small className="block">
              {c.tools ? "自定义工具" : "默认工具"}{" "}
              {allowedTools(c.tools).length}/{totalTools} ·{" "}
              {c.expires_at == null
                ? "永久有效"
                : stamp(c.expires_at) + " 到期"}
            </small>
            <small>
              {c.last_used ? "上次调用 " + stamp(c.last_used) : "尚未调用"}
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
  );
}
