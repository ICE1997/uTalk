import { useEffect, useState } from "react";
import { isTauri } from "@tauri-apps/api/core";
import { Switch } from "@base-ui/react/switch";
import {
  Activity,
  Cable,
  ChevronRight,
  ContactRound,
  Monitor,
  Power,
  Radio,
  RefreshCw,
  SlidersHorizontal,
  WifiOff,
} from "lucide-react";
import { Button } from "@/components/ui/button";
import { Select } from "@/components/ui/select";
import { SettingsPage } from "./SettingsPage";
import type { NetworkPrefs } from "@/types/session";
import { useSession, canText } from "@/stores/session";
import { NativeDiagnostics } from "./NativeDiagnostics";
import { NetworkAddresses } from "./NetworkAddresses";
import { Directory } from "@/features/contacts/Directory";
import "@/styles/features/network.css";

const titles = {
  network: "网络与连接",
  addresses: "定向地址",
  advanced: "高级设置",
  logs: "网络诊断",
};
export type NetworkPage = keyof typeof titles;
export type NetworkControls = {
  disabled: boolean;
  save: (patch: Partial<NetworkPrefs>, message?: string) => Promise<boolean>;
};
const protocols = [
  {
    label: "兼容模式",
    description: "可连接 uTalk、内网通和飞鸽。",
    nativeOnly: false,
    nwt: true,
  },
  {
    label: "仅内网通",
    description:
      "使用内网通原生协议，消息未加密。停用飞鸽互通、uTalk 加密聊天和 uTalk 群。",
    nativeOnly: true,
    nwt: true,
  },
  {
    label: "关闭内网通",
    description: "停用内网通原生协议，保留 uTalk 和飞鸽互通。",
    nativeOnly: false,
    nwt: false,
  },
];

function ConnectionStatus({
  advanced,
  disabled,
}: {
  advanced: boolean;
  disabled: boolean;
}) {
  const { connect, disconnect } = useSession.getState();
  const mode = useSession((s) => s.mode);
  const waiting = useSession((s) => s.waiting);
  const network = useSession((s) => s.network);
  const peers = useSession((s) => s.peers);
  const local = mode === "local";
  const prefs = network?.prefs;
  const nativeOnly = !local && !!prefs?.nativeOnly;
  const Icon = waiting ? WifiOff : local ? Monitor : mode ? Radio : Cable;
  const status = waiting
    ? "等待重连"
    : local
      ? "本机测试"
      : mode
        ? nativeOnly
          ? "仅内网通原生"
          : "局域网已连接"
        : "未连接";
  const count = Object.values(peers).filter((p) => p.online && !p.seat).length;
  function detail() {
    if (waiting) return waiting + "，每 5 秒自动重试";
    if (advanced && mode === "lan") return "断开后可切换网卡和协议";
    if (local) return "仅连接本机回声助手";
    if (!mode)
      return prefs?.broadcast === false
        ? "仅向定向地址发送上线通知"
        : "上线后自动发现局域网设备";
    return count ? "已发现 " + count + " 台设备" : "尚未发现设备";
  }
  return (
    <section
      className="link-summary"
      data-waiting={!!waiting}
      data-idle={!mode}
    >
      <Icon aria-hidden />
      <div className="min-w-0 flex-1">
        <strong>{status}</strong>
        <p>{detail()}</p>
      </div>
      <Button
        size="sm"
        variant={mode ? "outline" : "default"}
        disabled={disabled}
        onClick={() => (mode ? disconnect() : connect("lan"))}
      >
        {mode ? "断开连接" : "开始发现"}
      </Button>
    </section>
  );
}

function NetworkHome({
  disabled,
  save,
  open,
}: { open: (page: NetworkPage) => void } & NetworkControls) {
  const prefs = useSession((s) => s.network?.prefs);
  const count = prefs?.manual.length ?? 0;
  const pages = [
    [
      "addresses",
      ContactRound,
      count ? count + " 个地址" : "通过 IP 添加联系人",
    ],
    ["advanced", SlidersHorizontal, "网卡与协议"],
    ["logs", Activity, "连接状态与日志"],
  ] as const;
  return (
    <div className="network-home">
      <div className="preference">
        <Power aria-hidden />
        <div>
          <label htmlFor="auto-connect">启动后自动上线</label>
          <p>仅在可信网络开启</p>
        </div>
        <Switch.Root
          className="setting-switch"
          aria-label="启动后自动上线"
          id="auto-connect"
          checked={prefs?.autoConnect ?? false}
          disabled={disabled}
          onCheckedChange={(v) => void save({ autoConnect: v })}
        >
          <Switch.Thumb />
        </Switch.Root>
      </div>
      <div className="preference">
        <Radio aria-hidden />
        <div>
          <label htmlFor="broadcast">广播发现</label>
          <p>
            {prefs?.broadcast === false
              ? "仅向定向地址发送上线通知"
              : count
                ? "关闭后仅向定向地址发送上线通知"
                : "关闭前请先添加定向地址"}
          </p>
        </div>
        <Switch.Root
          className="setting-switch"
          aria-label="广播发现"
          id="broadcast"
          checked={prefs?.broadcast ?? true}
          disabled={disabled}
          onCheckedChange={(v) => void save({ broadcast: v })}
        >
          <Switch.Thumb />
        </Switch.Root>
      </div>
      <div className="network-links">
        {pages.map(([page, Icon, hint]) => (
          <button
            key={page}
            type="button"
            aria-label={titles[page]}
            onClick={() => open(page)}
          >
            <Icon aria-hidden />
            <span>{titles[page]}</span>
            <small>{hint}</small>
            <ChevronRight aria-hidden />
          </button>
        ))}
      </div>
    </div>
  );
}

function RefreshAdapters({
  loading,
  reload,
  disabled,
}: {
  loading: boolean;
  reload: () => void;
  disabled: boolean;
}) {
  return (
    <Button variant="ghost" size="sm" disabled={disabled} onClick={reload}>
      <RefreshCw className={loading ? "animate-spin" : ""} /> 刷新网卡
    </Button>
  );
}

function ProtocolOptions({ disabled, save }: NetworkControls) {
  const prefs = useSession((s) => s.network?.prefs);
  return (
    <fieldset
      className="network-protocols"
      disabled={disabled}
      role="radiogroup"
      aria-label="通信协议"
    >
      <legend>通信协议</legend>
      {protocols.map(({ label, description, nwt, nativeOnly }) => {
        const checked =
          !!prefs?.nativeOnly === nativeOnly && (prefs?.nwt !== false) === nwt;
        return (
          <label key={label}>
            <input
              type="radio"
              name="protocol"
              aria-label={label}
              aria-describedby={"protocol-" + label}
              checked={checked}
              onChange={() => void save({ nativeOnly, nwt })}
            />
            <span>
              {label}
              <small id={"protocol-" + label}>
                {description}
                {nativeOnly && checked && " 2425 已停用。"}
              </small>
            </span>
          </label>
        );
      })}
    </fieldset>
  );
}

function NetworkLogs({
  refreshing,
  refreshButton,
}: {
  refreshing: boolean;
  refreshButton: React.ReactNode;
}) {
  const peers = useSession((s) => s.peers);
  const mode = useSession((s) => s.mode);
  const bound = useSession((s) => s.bound);
  const waiting = useSession((s) => s.waiting);
  const tcp = useSession((s) => s.tcp);
  const network = useSession((s) => s.network);
  const log = useSession((s) => s.log);
  const adapters = network?.interfaces ?? [];
  const discovered = Object.values(peers).filter((p) => p.online && !p.seat);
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

export function NetworkPanel({
  page,
  open,
  back,
}: {
  page: NetworkPage;
  open: (value: NetworkPage) => void;
  back: () => void;
}) {
  const [ip, setIp] = useState("");
  const [notice, setNotice] = useState("");
  const [error, setError] = useState("");
  const [pending, setPending] = useState(false);
  const [loading, setLoading] = useState(isTauri());
  const { inspect, configure } = useSession.getState();
  const network = useSession((s) => s.network);
  const mode = useSession((s) => s.mode);
  const bound = useSession((s) => s.bound);
  const waiting = useSession((s) => s.waiting);
  const busy = useSession((s) => s.busy);
  const sessionError = useSession((s) => s.error);
  const disabled = pending || busy || loading || !network;
  const prefs = network?.prefs;
  const adapters = network?.interfaces ?? [];
  const home = page === "network";
  const advanced = page === "advanced";
  function feedback(message: string, failed = false) {
    setNotice(failed ? "" : message);
    setError(failed ? message : "");
  }
  useEffect(() => {
    feedback("");
  }, [page]);
  useEffect(() => {
    if (!isTauri()) return;
    let active = true;
    inspect()
      .catch((e) => {
        if (active) setError(String(e));
      })
      .finally(() => {
        if (active) setLoading(false);
      });
    return () => {
      active = false;
    };
  }, [inspect, bound, waiting]);
  async function save(patch: Partial<NetworkPrefs>, message = "已保存") {
    if (!prefs || disabled) return false;
    setPending(true);
    setError("");
    setNotice("");
    try {
      await configure({ ...prefs, ...patch });
      setNotice(message);
      return true;
    } catch (e) {
      setError(String(e));
      return false;
    } finally {
      setPending(false);
    }
  }

  async function reload() {
    setLoading(true);
    setError("");
    setNotice("");
    try {
      await inspect();
    } catch (e) {
      setError(String(e));
    } finally {
      setLoading(false);
    }
  }

  const refreshButton = (
    <RefreshAdapters
      loading={loading}
      disabled={!isTauri() || pending || busy || loading}
      reload={reload}
    />
  );
  const issue =
    error || (home || advanced || page === "addresses" ? sessionError : "");
  return (
    <SettingsPage
      title={titles[page]}
      back={home ? back : () => open("network")}
      backLabel={home ? "返回设置" : "返回网络与连接"}
      busy={pending}
      className="network-dialog"
      actions={
        notice &&
        !issue && (
          <span role="status" className="truncate text-xs text-primary">
            {notice}
          </span>
        )
      }
    >
      {(home || advanced) && (
        <ConnectionStatus advanced={advanced} disabled={disabled} />
      )}
      {issue && (
        <p className="text-destructive wrap-anywhere" role="alert">
          {issue}
        </p>
      )}
      {home && <NetworkHome disabled={disabled} save={save} open={open} />}
      {advanced && (
        <section className="network-body network-advanced">
          <div className="network-heading">
            <label htmlFor="adapter">通信网卡</label>
            {refreshButton}
          </div>
          <Select
            id="adapter"
            disabled={disabled || mode === "lan"}
            value={prefs?.adapter ?? ""}
            onChange={(e) => void save({ adapter: e.target.value })}
          >
            <option value="">自动（所有网卡）</option>
            {prefs?.adapter &&
              !adapters.some((i) => i.id === prefs.adapter) && (
                <option value={prefs.adapter}>已选网卡暂不可用</option>
              )}
            {adapters
              .filter((a, i) => adapters.findIndex((v) => v.id === a.id) === i)
              .map((a) => (
                <option key={a.id} value={a.id}>
                  {a.name} · {a.ip}
                </option>
              ))}
          </Select>

          <ProtocolOptions disabled={disabled || mode === "lan"} save={save} />
          <Directory
            disabled={disabled}
            pending={setPending}
            finish={feedback}
          />
        </section>
      )}
      {page === "addresses" && (
        <NetworkAddresses
          disabled={disabled}
          save={save}
          ip={ip}
          setIp={setIp}
          feedback={feedback}
        />
      )}
      {page === "logs" && (
        <NetworkLogs
          refreshing={loading || pending || busy}
          refreshButton={refreshButton}
        />
      )}
      {!isTauri() && <p className="hint">请在桌面端管理网络设置。</p>}
    </SettingsPage>
  );
}
