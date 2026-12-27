import { useState } from "react";
import { Select } from "@/components/ui/select";
import type { Status } from "@/types/mcp";
import { toolNames } from "./McpTools";
import { stamp } from "./grantPolicy";

const writes = new Set([
  "send_message",
  "send_group_message",
  "send_reply",
  "send_attachment",
  "retry_send",
  "create_action",
]);

const diagnostics: Record<string, string> = {
  "授权已变化、过期或应用锁定": "请先解锁 uTalk，再核对客户端授权和有效期。",
  读取本机记录失败: "请在 uTalk 中确认记录仍可读取，再重试。",
  工具未授权: "请在「编辑授权 → 工具权限」中核对这个工具。",
  请求超时: "请稍后重试，并检查客户端连接状态。",
  文件或目录校验失败: "请核对文件路径、附件权限，并确认文件未被移动或修改。",
  参数或访问范围不符: "请核对调用参数、授权会话和可查询的最近天数。",
};

export function McpAudit({ status }: { status: Status }) {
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
