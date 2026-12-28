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
import { useSession, discoveredPeers } from "@/stores/session";

import {
  protocols,
  titles,
  type NetworkControls,
  type NetworkPage,
} from "./networkPages";

export function ConnectionStatus({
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
  const count = useSession((s) => discoveredPeers(s.peers).length);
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

export function NetworkHome({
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

export function RefreshAdapters({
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

export function ProtocolOptions({ disabled, save }: NetworkControls) {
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
