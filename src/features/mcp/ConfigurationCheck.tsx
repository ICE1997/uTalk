import type { Status } from "@/types/mcp";
import { expired } from "./grantPolicy";
import { isMac } from "@/lib/platform";

export function ConfigurationCheck({
  status,
  now,
}: {
  status: Status;
  now: number;
}) {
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
          」的授权已到期，在「编辑授权」中续期。
        </p>
      )}
      <p className="mcp-caption">
        {!status.available
          ? isMac
            ? "未找到 utalk-mcp，需重新安装 uTalk"
            : "utalk-mcp.exe 需与 uTalk 在同一目录"
          : !status.enabled
            ? "MCP 服务未开启"
            : !status.clients.length
              ? "尚无客户端"
              : ended.length === status.clients.length
                ? "授权均已到期"
                : !active.length
                  ? "核对客户端启动路径，调用一次工具后刷新"
                  : "已连接：" + active.map((c) => c.name).join("、")}
      </p>
    </>
  );
}
