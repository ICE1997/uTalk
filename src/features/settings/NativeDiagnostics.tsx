import { useEffect, useId, useState } from "react";
import { invoke, isTauri } from "@tauri-apps/api/core";
import { Download, CircleCheck, CircleAlert, ChevronRight } from "lucide-react";
import { Button } from "@/components/ui/button";
import "@/diagnostics.css";

const signals = {
  discoveryUnavailable: "UDP 9011 监听失败，等待重试",
  sessionUnavailable: "UDP 9012 原生服务不可用，等待重试",
  listenerRestored: "原生监听已恢复",
  announcementFailed: "发现通知发送失败，请检查网卡",
  sessionLost: "原生会话断开",
  handshakeTimeout: "名片或就绪通知超时",
  invalidFrame: "报文格式或设备标识不匹配",
  retry: "正在重试原生连接",
  reconnected: "原生会话已恢复",
  identityConflict: "同一地址的设备标识发生变化",
  nativeOnly: "互通已结束，原生连接保留",
  rosterRetry: "已向群主重新请求成员名单",
  presenceProbe: "已向静默设备定向复查在线状态",
  shareStartRequested: "对方请求群文件，未声明续传",
  shareResumeRequested: "对方请求群文件并声明续传",
  shareResumed: "群文件重试已从非零偏移完成",
  shareRestarted: "群文件重试已从头传完",
  profileUpdated: "对方名片已更新",
  duplicateMessage: "已忽略重复消息并再次确认",
  messageDeferred: "未接收完整消息，请检查文件连接或队列",
  receiptTimeout: "原生文字回执超时",
  fileCompleted: "附件传输完成",
  fileFailed: "附件传输失败或已过期",
  fileTimeout: "文件邀请过期或传输超时",
  fileConnectionLost: "文件连接中断或对方拒绝连接",
  fileAccessDenied: "无法读写文件，请检查权限",
  fileInvalid: "传输数据或文件信息校验失败",
  fileCancelled: "附件传输已取消",
  fileRejected: "文件邀请已拒绝",
};
type Native = {
  nativeOnly?: boolean;
  enabled: boolean;
  secureOnly: boolean;
  hasTargets: boolean;
  discovery: boolean;
  sessions: boolean;
  files: boolean;
  retrySeconds: number | null;
  devices: number;
  profiles: number;
  chat: number;
  filePeers: number;
  folderPeers: number;
  groupPeers: number;
  tracing: boolean;
  commands: {
    code: number;
    outgoing: boolean;
    known: boolean;
    count: number;
  }[];
  events: { signal: keyof typeof signals; agoSeconds: number; count: number }[];
};
type Report = {
  state: "disconnected" | "local" | "waiting" | "lan";
  native: Native | null;
  recovery: {
    wakes: number;
    adapterChanges: number;
    interruptions: number;
    restored: number;
  };
};
function summary({ state, native: n }: Report) {
  if (state === "waiting") return "正在等待网卡或端口恢复";
  if (state === "local") return "本机测试不启动内网通服务";
  if (state !== "lan" || !n) return "连接局域网后可检查原生服务";
  if (!n.enabled) return "内网通设备发现已关闭";
  if (n.secureOnly) return "仅加密模式已停用原生服务";
  if (n.retrySeconds !== null)
    return (
      (n.discovery
        ? "请检查 UDP 9012 和文件监听端口"
        : "请检查 UDP 9011 端口占用") +
      "，约 " +
      n.retrySeconds +
      " 秒后重试"
    );
  if (!n.hasTargets) return "请添加定向地址或开启广播发现";
  if (!n.devices) return "尚未发现内网通设备，请检查网卡和发现范围";
  if (!n.sessions) return "已启动发现，原生会话未启用";
  if (!n.profiles) return "已发现设备，等待名片和就绪通知";
  if (!n.chat) return "已收到名片，等待对方提供文字能力";
  if (!n.files) return "本机文件服务不可用，请检查 TCP 端口";
  if (!n.filePeers) return "已有文字连接，等待对方提供文件端口";
  return "已建立原生连接，支持图片和文件";
}
function ago(seconds: number) {
  if (seconds < 5) return "刚刚";
  if (seconds < 60) return seconds + " 秒前";
  if (seconds < 3600) return Math.floor(seconds / 60) + " 分钟前";
  return Math.floor(seconds / 3600) + " 小时前";
}
export function NativeDiagnostics({ refreshing }: { refreshing: boolean }) {
  const exportHint = useId();
  const [showCommands, setShowCommands] = useState(false);
  const [report, setReport] = useState<Report>();
  const [error, setError] = useState("");
  const [exporting, setExporting] = useState(false);
  const [changing, setChanging] = useState(false);
  async function trace(enabled: boolean) {
    setChanging(true);
    setNotice("");
    try {
      await invoke("trace_native", { enabled });
      setReport(await invoke<Report>("network_diagnostics"));
    } catch (e) {
      setNotice("切换命令记录失败，" + String(e));
    } finally {
      setChanging(false);
    }
  }
  const [notice, setNotice] = useState("");
  useEffect(() => {
    if (!isTauri() || refreshing) return;
    let cancelled = false;
    let timer: number | undefined;
    async function read() {
      try {
        const response = await invoke<Report>("network_diagnostics");
        if (!cancelled) {
          setReport(response);
          setError("");
        }
      } catch (e) {
        if (!cancelled) {
          setError(String(e));
          setReport(undefined);
        }
      } finally {
        if (!cancelled) timer = window.setTimeout(read, 5000);
      }
    }
    void read();
    return () => {
      cancelled = true;
      window.clearTimeout(timer);
    };
  }, [refreshing]);
  async function save() {
    if (exporting) return;
    setExporting(true);
    setNotice("");
    try {
      // The backend creates a fresh report. Do not pass the UI log or any names.
      if (await invoke<boolean>("export_diagnostics"))
        setNotice("脱敏报告已保存");
    } catch (e) {
      setNotice("保存失败，请重试。" + String(e));
    } finally {
      setExporting(false);
    }
  }
  if (!isTauri()) return null;
  const n = report?.native;
  const tracking = report?.state === "lan" && n?.enabled && !n.secureOnly;
  const warning =
    report?.state === "waiting" ||
    (tracking &&
      (n.retrySeconds !== null ||
        !n.discovery ||
        !n.sessions ||
        !n.hasTargets ||
        !n.files));
  const counts = [
    ["设备", n?.devices],
    ["名片", n?.profiles],
    ["文字", n?.chat],
    ["文件", n?.filePeers],
    ["文件夹", n?.folderPeers],
    ["群聊", n?.groupPeers],
  ] as const;
  const recovery = report?.recovery;
  return (
    <section className="native-diagnostics" aria-label="内网通原生诊断">
      <div className="network-heading">
        <strong>内网通连接</strong>
        <Button
          variant="ghost"
          size="sm"
          onClick={save}
          aria-describedby={exportHint}
          disabled={exporting || !report}
        >
          <Download />
          {exporting ? "正在导出…" : "导出脱敏报告"}
        </Button>
      </div>
      {report && (
        <div className="diagnostic-card" data-warning={!!warning}>
          <div className="diagnostic-summary">
            {warning ? (
              <CircleAlert />
            ) : tracking && n.sessions ? (
              <CircleCheck />
            ) : null}
            <span>{summary(report)}</span>
          </div>
          {tracking && (
            <>
              {n.nativeOnly && (
                <p className="hint">仅内网通原生 · 不监听 UDP / TCP 2425</p>
              )}
              <div className="diagnostic-ports">
                {(
                  [
                    ["UDP 9011", n.discovery],
                    ["UDP 9012", n.sessions],
                    ["文件 TCP", n.files],
                  ] as const
                ).map(([name, on]) => (
                  <span key={name} data-on={on}>
                    {name} {on ? "监听中" : "未启用"}
                  </span>
                ))}
              </div>
              <dl>
                {counts.map(([label, value]) => (
                  <div key={label}>
                    <dt>{label}</dt>
                    <dd>{value}</dd>
                  </div>
                ))}
              </dl>
            </>
          )}
        </div>
      )}
      {!report && <p className="hint">{error || "正在检查连接…"}</p>}
      {recovery &&
        !!(
          recovery.wakes ||
          recovery.interruptions ||
          recovery.adapterChanges ||
          recovery.restored
        ) && (
          <p className="hint">
            唤醒 {recovery.wakes}　网卡变化 {recovery.adapterChanges}　中断{" "}
            {recovery.interruptions}　恢复 {recovery.restored}
          </p>
        )}
      {n && n.events.length > 0 && (
        <details className="diagnostic-events">
          <summary>
            <ChevronRight />
            {signals[n.events[0].signal]}
            <small>{ago(n.events[0].agoSeconds)}</small>
          </summary>
          <ol aria-label="原生连接事件">
            {n.events.map(({ signal, agoSeconds, count }, index) => (
              <li key={index}>
                <span>
                  {signals[signal]}
                  {count > 1 ? " × " + count : ""}
                </span>
                <small>{ago(agoSeconds)}</small>
              </li>
            ))}
          </ol>
        </details>
      )}
      {tracking && (
        <div className="diagnostic-events">
          <div className="diagnostic-trace">
            <button
              type="button"
              aria-expanded={showCommands}
              aria-label="原生命令记录"
              onClick={() => setShowCommands(!showCommands)}
            >
              <ChevronRight aria-hidden />
              原生命令记录
              {n.tracing && <small role="status">记录中</small>}
            </button>
            {(showCommands || n.tracing) && (
              <Button
                size="sm"
                variant="outline"
                disabled={changing}
                onClick={() => trace(!n.tracing)}
              >
                {n.tracing ? "停止并清空" : "开始记录命令号"}
              </Button>
            )}
          </div>
          {showCommands && (
            <p className="hint">
              {n.tracing
                ? "停止记录或重连后清空。"
                : "仅记录方向、命令号、识别状态和次数，不含正文。"}
            </p>
          )}
          {showCommands &&
            n.tracing &&
            (n.commands.length ? (
              <ol aria-label="原生命令">
                {n.commands.map(({ outgoing, code, count, known }, i) => (
                  <li key={i}>
                    <span>
                      {outgoing ? "发送" : "接收"} · {code}
                      {known ? "" : " · 未识别"}
                    </span>
                    <small>× {count}</small>
                  </li>
                ))}
              </ol>
            ) : (
              <p className="hint">等待新的原生命令…</p>
            ))}
        </div>
      )}
      <p className="hint" id={exportHint}>
        {n?.tracing && "报告包含最近 64 条命令记录。"}
        报告不含 IP、姓名、设备标识、文件名或消息正文。
      </p>
      {notice && (
        <p role="status" className="diagnostic-notice">
          {notice}
        </p>
      )}
    </section>
  );
}
