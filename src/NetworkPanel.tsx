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
import { useSession, displayName, type NetworkPrefs } from "./session";

const tabs = { network: "连接方式", addresses: "定向地址", logs: "网络诊断" };
export type NetworkTab = keyof typeof tabs;

function addressError(value: string, prefs: NetworkPrefs) {
  const parts = value.split(".");
  if (
    parts.length !== 4 ||
    parts.some((v) => !/^(0|[1-9]\d{0,2})$/.test(v) || Number(v) > 255) ||
    [0, 127].includes(Number(parts[0])) ||
    Number(parts[0]) >= 224
  )
    return "请输入有效的对端 IPv4 地址";
  if (prefs.manual.includes(value)) return "这个地址已添加";
  if (prefs.manual.length >= 32) return "最多保存 32 个定向地址";
}

export function NetworkPanel({ initial }: { initial: NetworkTab }) {
  const [tab, setTab] = useState(initial);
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
  const online = Object.values(peers).filter((p) => p.online);
  const nwt = online.filter((p) => p.client === "内网通").length;
  const local = mode === "local";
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
    const value = ip.trim();
    const issue = addressError(value, prefs);
    if (issue) {
      setError(issue);
      setNotice("");
      return;
    }
    if (
      await save(
        { manual: [...prefs.manual, value] },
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
                  ? "局域网已连接"
                  : "未连接"}
          </strong>
          <p>
            {waiting
              ? "每 5 秒自动重试"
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
                  maxLength={15}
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
              支持可互通的不同网段。对方通过 2425 端口回应后会出现在联系人列表。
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
              const peer = online.find((p) => p.addr === addr + ":2425");
              return (
                <div className="network-row" key={addr}>
                  <i data-active={!!peer} />
                  <span>{addr}</span>
                  <small className="truncate">
                    {peer
                      ? displayName(peer)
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
              在线 {online.length}　内网通 {nwt}　IPMsg {online.length - nwt}
            </p>
            <div className="network-heading">
              <strong>连接日志</strong>
              <small>最近 100 条 · 不含正文</small>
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
