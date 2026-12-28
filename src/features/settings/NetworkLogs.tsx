import { Cable, ChevronRight } from "lucide-react";
import { useSession } from "@/stores/session";
import { NativeDiagnostics } from "./NativeDiagnostics";

export function NetworkLogs({
  refreshing,
  refreshButton,
}: {
  refreshing: boolean;
  refreshButton: React.ReactNode;
}) {
  const mode = useSession((s) => s.mode);
  const bound = useSession((s) => s.bound);
  const waiting = useSession((s) => s.waiting);
  const tcp = useSession((s) => s.tcp);
  const network = useSession((s) => s.network);
  const log = useSession((s) => s.log);
  const adapters = network?.interfaces ?? [];
  const nativeOnly = mode === "lan" && network?.prefs.nativeOnly;
  return (
    <div className="network-body">
      <NativeDiagnostics
        key={String(mode) + bound + waiting}
        refreshing={refreshing}
      />
      <div className="network-heading">
        <strong>本机 IPv4</strong>
        {refreshButton}
      </div>
      {bound && (
        <p className="hint">
          UDP {bound} ·{" "}
          {nativeOnly ? "仅内网通原生" : tcp ? "TCP 文件可用" : "仅文字"}
        </p>
      )}
      {adapters.map((a) => (
        <div className="network-row" key={a.id + a.ip}>
          <Cable aria-hidden />
          <span className="truncate" title={a.name}>
            {a.name}
          </span>
          {a.ip === bound.split(":")[0] && <small>监听中</small>}
          <code>
            {a.ip}/{a.prefix}
          </code>
        </div>
      ))}
      {!adapters.length && (
        <p className="hint">
          {refreshing ? "正在读取网卡…" : "没有可用的局域网网卡"}
        </p>
      )}

      <details className="network-log">
        <summary>
          <ChevronRight aria-hidden />
          连接日志
        </summary>
        <div className="log">
          {log.length ? (
            log.map((line, i) => <p key={i}>{line}</p>)
          ) : (
            <p className="network-blank">暂无网络事件</p>
          )}
        </div>
      </details>
    </div>
  );
}
