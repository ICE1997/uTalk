import { useShallow } from "zustand/react/shallow";
import { Cable, ChevronRight } from "lucide-react";
import { useSession, canText, discoveredPeers } from "@/stores/session";
import { NativeDiagnostics } from "./NativeDiagnostics";

export function NetworkLogs({
  refreshing,
  refreshButton,
}: {
  refreshing: boolean;
  refreshButton: React.ReactNode;
}) {
  const discovered = useSession(useShallow((s) => discoveredPeers(s.peers)));
  const mode = useSession((s) => s.mode);
  const bound = useSession((s) => s.bound);
  const waiting = useSession((s) => s.waiting);
  const tcp = useSession((s) => s.tcp);
  const network = useSession((s) => s.network);
  const log = useSession((s) => s.log);
  const adapters = network?.interfaces ?? [];
  const online = discovered.filter(canText);
  const nwt = online.filter((p) => p.client === "内网通").length;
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
        <p className="protocol-note">
          在线 {discovered.length}　可聊天 {online.length}（内网通 {nwt}
          ，IPMsg {online.length - nwt}）　仅名片{" "}
          {discovered.filter((p) => !canText(p) && p.native_profile).length}
          　仅发现{" "}
          {
            discovered.filter((p) => p.discovery_only && !p.native_profile)
              .length
          }
        </p>

        <p className="hint">仅本机显示，不随报告导出。</p>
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
