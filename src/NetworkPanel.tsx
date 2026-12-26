import { OwnCard } from "./OwnCard";
import { useEffect, useState } from "react";
import { isTauri } from "@tauri-apps/api/core";
import { Switch } from "@base-ui/react/switch";
import {
  Cable,
  ChevronRight,
  Monitor,
  Network,
  Plus,
  Radio,
  RefreshCw,
  Trash2,
  WifiOff,
} from "lucide-react";
import { Button } from "@/components/ui/button";
import {
  DialogDescription,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { Input } from "@/components/ui/input";
import {
  useSession,
  displayName,
  canText,
  discoveryLabel,
  type NetworkPrefs,
  type Adapter,
} from "./session";

import { NativeDiagnostics } from "./NativeDiagnostics";
import { Directory } from "./Directory";
import { validIp } from "./contactList";

const tabs = {
  network: "连接方式",
  addresses: "定向地址",
  directory: "通讯录",
  logs: "网络诊断",
};
export type NetworkTab = keyof typeof tabs;

function addressError(
  values: string[],
  prefs: NetworkPrefs,
  adapters: Adapter[],
) {
  if (!values.length || !values.every(validIp))
    return "请输入有效的对端 IPv4 地址";
  if (values.some((v) => adapters.some((a) => a.ip === v)))
    return "不能添加本机地址";
  if (values.some((v) => prefs.manual.includes(v))) return "这个地址已添加";
  if (new Set(values).size !== values.length) return "输入中有重复地址";
  if (prefs.manual.length + values.length > 32) return "最多保存 32 个定向地址";
}

// Show subnet matches, not a guessed OS route (VPN route metrics may differ).
function subnetHint(addr: string, adapters: Adapter[], selected: string) {
  const numeric = (ip: string) =>
    ip.split(".").reduce((n, v) => n * 256 + Number(v), 0);
  const matches = adapters
    .filter(
      (a) =>
        a.prefix > 0 &&
        a.prefix <= 32 &&
        (numeric(a.ip) ^ numeric(addr)) >>> (32 - a.prefix) === 0,
    )
    .sort((a, b) => b.prefix - a.prefix);
  if (selected && !adapters.some((a) => a.id === selected))
    return "已选网卡暂不可用";
  const match = selected ? matches.find((a) => a.id === selected) : matches[0];
  if (!match)
    return matches.length
      ? "目标匹配其他网卡，请检查所选网卡"
      : "跨网段，请确认双向可达";
  const overlap = !selected && matches.some((a) => a.id !== match.id);
  return (
    (overlap ? "多网卡匹配，最长前缀 " : "同网段 ") +
    match.name +
    " /" +
    match.prefix
  );
}

export function NetworkPanel({ initial }: { initial: NetworkTab }) {
  const [tab, setTab] = useState(initial);
  const [department, setDepartment] = useState<string>();
  const [ip, setIp] = useState("");
  const [notice, setNotice] = useState("");
  const [error, setError] = useState("");
  const [pending, setPending] = useState(false);
  const [loading, setLoading] = useState(isTauri());
  const {
    network,
    inspect,
    configure,
    mode,
    bound,
    waiting,
    tcp,
    peers,
    log,
    busy,
    connect,
    disconnect,
    refresh,
    error: sessionError,
  } = useSession();
  const disabled = pending || busy || loading || !network;
  const prefs = network?.prefs;
  const adapters = network?.interfaces ?? [];
  const discovered = Object.values(peers).filter((p) => p.online && !p.seat);
  const online = discovered.filter(canText);
  const nwt = online.filter((p) => p.client === "内网通").length;
  const local = mode === "local";
  const nativeOnly = !local && !!prefs?.nativeOnly;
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
    if (!prefs || disabled) return;
    setPending(true);
    setError("");
    setNotice("");
    try {
      await configure({ ...prefs, ...patch });
      setNotice(message);
      return true;
    } catch (e) {
      setError(String(e));
    } finally {
      setPending(false);
    }
  }
  async function add() {
    if (!prefs) return;
    const values = ip
      .trim()
      .split(/[\s,，、;；]+/u)
      .filter(Boolean);
    const issue = addressError(values, prefs, adapters);
    if (issue) {
      setError(issue);
      setNotice("");
      return;
    }
    if (
      await save(
        { manual: [...prefs.manual, ...values] },
        mode === "lan"
          ? "已添加，连接可用时将定向发现"
          : "已保存，连接局域网后生效",
      )
    )
      setIp("");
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
  const Icon = waiting ? WifiOff : local ? Monitor : mode ? Radio : Cable;
  return (
    <>
      <DialogHeader>
        <DialogTitle>网络与连接</DialogTitle>
        <DialogDescription className="sr-only">
          选择通信网卡、管理定向地址或查看网络诊断。
        </DialogDescription>
      </DialogHeader>
      <section className="link-summary" data-waiting={!!waiting}>
        <Icon aria-hidden />
        <div className="min-w-0 flex-1">
          <strong>
            {waiting
              ? "等待重连"
              : local
                ? "本机测试"
                : mode
                  ? nativeOnly
                    ? "仅内网通原生"
                    : "局域网已连接"
                  : "未连接"}
          </strong>
          <p>
            {waiting
              ? "每 5 秒自动重试"
              : nativeOnly
                ? "UDP 9011 / 9012 · 2425 已停用"
                : mode
                  ? "UDP " + bound + " · " + (tcp ? "TCP 文件可用" : "仅文字")
                  : prefs?.broadcast === false
                    ? "仅定向发现 · UDP 2425"
                    : "广播发现 · UDP 2425"}
          </p>
        </div>
        <Button
          size="sm"
          variant="outline"
          disabled={disabled}
          onClick={() => (mode ? disconnect() : connect("lan"))}
        >
          {mode ? "断开连接" : "开始发现"}
        </Button>
      </section>
      {waiting && <p className="text-destructive">{waiting}</p>}
      <div className="network-nav" aria-label="网络选项">
        {(Object.keys(tabs) as NetworkTab[]).map((id) => (
          <button
            disabled={pending}
            key={id}
            aria-pressed={tab === id}
            onClick={() => {
              setTab(id);
              setNotice("");
              setError("");
            }}
          >
            {tabs[id]}
          </button>
        ))}
      </div>
      <div className="network-body">
        {tab === "directory" && (
          <Directory
            disabled={disabled}
            pending={setPending}
            finish={(message, failed) => {
              setError(failed ? message : "");
              setNotice(failed ? "" : message);
            }}
          />
        )}
        {tab === "network" && (
          <>
            <div className="network-heading">
              <label htmlFor="adapter">通信网卡</label>
              <Button
                variant="ghost"
                size="sm"
                onClick={reload}
                disabled={!isTauri() || pending || loading}
              >
                <RefreshCw className={loading ? "animate-spin" : ""} /> 刷新网卡
              </Button>
            </div>
            <select
              id="adapter"
              disabled={disabled || mode === "lan"}
              value={prefs?.adapter ?? ""}
              onChange={(e) => void save({ adapter: e.target.value })}
            >
              <option value="">自动选择（所有可用网卡）</option>
              {prefs?.adapter &&
                !adapters.some((i) => i.id === prefs.adapter) && (
                  <option value={prefs.adapter}>已选网卡暂不可用</option>
                )}
              {adapters
                .filter(
                  (a, i) => adapters.findIndex((v) => v.id === a.id) === i,
                )
                .map((a) => (
                  <option key={a.id} value={a.id}>
                    {a.name} · {a.ip}
                  </option>
                ))}
            </select>
            <p className="hint">
              {mode === "lan"
                ? "断开局域网连接后可切换网卡。"
                : "有 VPN 或虚拟网卡时，可指定办公网卡。"}
            </p>
            <div className="preference">
              <Radio aria-hidden />
              <div>
                <label htmlFor="broadcast">广播发现</label>
                <p>关闭后仅向已保存的地址主动发送上线通知。</p>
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
            <div className="preference">
              <Network aria-hidden />
              <div>
                <label htmlFor="auto-connect">启动后自动上线</label>
                <p>下次打开 uTalk 时按当前设置发现联系人。仅在可信网络开启。</p>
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
                <label htmlFor="nwt">内网通设备发现</label>
                <p>
                  用 UDP 9011 发现设备，用 UDP 9012
                  交换名片和文字。原生图片与文件通过双方协商的 TCP
                  端口传输，无需开启飞鸽/飞秋互通。
                </p>
              </div>
              <Switch.Root
                className="setting-switch"
                aria-label="内网通设备发现"
                id="nwt"
                checked={prefs?.nwt ?? true}
                disabled={disabled || mode === "lan" || !!prefs?.nativeOnly}
                onCheckedChange={(v) => void save({ nwt: v })}
              >
                <Switch.Thumb />
              </Switch.Root>
            </div>
            <div className="preference">
              <Cable aria-hidden />
              <div>
                <label htmlFor="native-only">仅使用内网通原生协议</label>
                <p id="native-only-note">
                  适合 2425
                  被占用时使用。保留内网通单聊和原生群聊，支持图片、文件和文件夹。停用飞鸽互通、uTalk
                  加密聊天及 uTalk 群。仍需 UDP 9011 和 9012。
                </p>
              </div>
              <Switch.Root
                className="setting-switch"
                aria-label="仅使用内网通原生协议"
                aria-describedby="native-only-note"
                id="native-only"
                checked={prefs?.nativeOnly ?? false}
                disabled={disabled || mode === "lan"}
                onCheckedChange={(v) =>
                  void save({ nativeOnly: v, nwt: v || prefs?.nwt !== false })
                }
              >
                <Switch.Thumb />
              </Switch.Root>
            </div>
            <OwnCard />
            <form
              className="mt-4"
              onSubmit={async (e) => {
                e.preventDefault();
                if (
                  department != null &&
                  (await save(
                    {
                      department: department
                        .split("/")
                        .map((s) => s.trim())
                        .join("/"),
                    },
                    "已保存我的部门",
                  ))
                )
                  setDepartment(undefined);
              }}
            >
              <label htmlFor="my-department">我的部门</label>
              <div className="mt-2 flex gap-2">
                <Input
                  id="my-department"
                  value={department ?? prefs?.department ?? ""}
                  maxLength={98}
                  disabled={disabled || mode === "lan"}
                  placeholder="选填，如 总部/研发/平台"
                  onChange={(e) => setDepartment(e.target.value)}
                />
                <Button
                  type="submit"
                  disabled={disabled || mode === "lan" || department == null}
                >
                  保存
                </Button>
              </div>
              <p className="hint">
                {mode === "lan" ? "断开连接后可更改设备发现和部门。" : ""}
                上线时会向对端公开部门，最多三级。
              </p>
            </form>
            <button
              className="network-link"
              onClick={() => {
                setTab("addresses");
                setNotice("");
                setError("");
              }}
            >
              管理定向地址
              <span>
                {prefs?.manual.length ?? 0} 个地址
                <ChevronRight />
              </span>
            </button>
          </>
        )}
        {tab === "addresses" && (
          <>
            <form
              onSubmit={(e) => {
                e.preventDefault();
                void add();
              }}
            >
              <label htmlFor="manual-ip">通过 IP 添加联系人</label>
              <div className="flex gap-2 mt-2">
                <Input
                  id="manual-ip"
                  value={ip}
                  onChange={(e) => {
                    setIp(e.target.value);
                    setError("");
                    setNotice("");
                  }}
                  placeholder="例如 192.168.1.25"
                  maxLength={640}
                  onPaste={(e) => {
                    const value = e.clipboardData.getData("text/plain");
                    if (!/[\r\n]/.test(value)) return;
                    e.preventDefault();
                    const input = e.currentTarget;
                    setIp(
                      ip.slice(0, input.selectionStart ?? 0) +
                        value.replace(/[\r\n]+/g, " ") +
                        ip.slice(input.selectionEnd ?? ip.length),
                    );
                    setError("");
                    setNotice("");
                  }}
                  autoComplete="off"
                  spellCheck={false}
                />
                <Button type="submit" disabled={disabled || !ip.trim()}>
                  <Plus />
                  添加
                </Button>
              </div>
            </form>
            <p className="hint">
              可粘贴多个地址，用空格、逗号或换行分隔。跨网段需双方可达，内网通原生发现和会话使用
              UDP 9011、9012。
            </p>
            <div className="network-heading mt-4">
              <strong>已保存地址 · {prefs?.manual.length ?? 0}/32</strong>
              {mode === "lan" && (
                <Button
                  size="sm"
                  variant="ghost"
                  disabled={disabled}
                  onClick={refresh}
                >
                  <RefreshCw />
                  重新发现
                </Button>
              )}
            </div>
            {!prefs?.manual.length && (
              <p className="network-blank">暂无定向地址</p>
            )}
            {prefs?.manual.map((addr) => {
              const peer = discovered.find((p) => p.addr === addr + ":2425");
              const old =
                !peer &&
                Object.values(peers).find(
                  (p) =>
                    !p.seat &&
                    !p.online &&
                    p.addr === addr + ":2425" &&
                    p.nwt_uid,
                );
              const moved =
                old && discovered.find((p) => p.nwt_uid === old.nwt_uid);
              const hint = moved
                ? "该设备现在位于 " + moved.addr.split(":")[0]
                : subnetHint(addr, adapters, prefs.adapter);
              return (
                <div className="network-row" key={addr}>
                  <i
                    data-active={!!peer && canText(peer)}
                    data-pending={!!peer && !canText(peer)}
                  />
                  <span className="min-w-0">
                    {addr}
                    <small className="block truncate" title={hint}>
                      {hint}
                    </small>
                  </span>
                  <small className="truncate">
                    {peer
                      ? peer.native_chat
                        ? displayName(peer) + " · " + discoveryLabel(peer)
                        : peer.discovery_only
                          ? peer.native_profile
                            ? displayName(peer) + " · 仅名片"
                            : "仅发现 · 等待原生名片"
                          : displayName(peer)
                      : mode === "lan" && !waiting
                        ? "未收到回应"
                        : "未连接"}
                  </small>
                  <Button
                    size="icon-sm"
                    variant="ghost"
                    aria-label={"移除 " + addr}
                    disabled={disabled}
                    onClick={() =>
                      void save(
                        { manual: prefs.manual.filter((v) => v !== addr) },
                        "已移除定向地址",
                      )
                    }
                  >
                    <Trash2 />
                  </Button>
                </div>
              );
            })}
          </>
        )}
        {tab === "logs" && (
          <>
            <NativeDiagnostics
              key={String(mode) + bound + waiting}
              refreshing={loading || pending || busy}
            />
            <div className="network-heading">
              <strong>本机 IPv4</strong>
              <Button
                variant="ghost"
                size="sm"
                disabled={!isTauri() || pending || loading}
                onClick={reload}
              >
                <RefreshCw className={loading ? "animate-spin" : ""} />
                刷新网卡
              </Button>
            </div>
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
                {loading ? "正在读取网卡…" : "没有可用的局域网网卡"}
              </p>
            )}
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
            <div className="network-heading">
              <strong>连接日志</strong>
              <small>仅本机显示 · 不随报告导出</small>
            </div>
            <div className="log">
              {log.length ? (
                log.map((line, i) => <p key={i}>{line}</p>)
              ) : (
                <p className="network-blank">暂无网络事件</p>
              )}
            </div>
          </>
        )}
      </div>
      {(error || sessionError) && (
        <p role="alert" className="text-destructive wrap-anywhere">
          {error || sessionError}
        </p>
      )}
      {!isTauri() ? (
        <p className="hint">请在 Windows 桌面端管理网络设置。</p>
      ) : (
        notice &&
        !error && (
          <p role="status" className="text-primary">
            {notice}
          </p>
        )
      )}
    </>
  );
}
