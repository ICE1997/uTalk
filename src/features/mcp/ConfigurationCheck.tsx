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
          」的授权已到期。请在「编辑授权」中更新有效期。
        </p>
      )}
      <p className="mcp-caption">
        {!status.available
          ? isMac
            ? "未找到 utalk-mcp，请重新安装 uTalk。"
            : "请将 utalk-mcp.exe 与桌面程序放在同一目录。"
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
