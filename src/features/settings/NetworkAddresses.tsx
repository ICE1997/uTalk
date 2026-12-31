import { Plus, RefreshCw, Trash2 } from "lucide-react";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import type { NetworkPrefs, Adapter } from "@/types/session";
import {
  useSession,
  displayName,
  canText,
  discoveryLabel,
} from "@/stores/session";
import type { NetworkControls } from "./NetworkPanel";
import { NetworkScan } from "./NetworkScan";

function validIp(ip: string) {
  const parts = ip.split(".");
  return (
    parts.length === 4 &&
    parts.every((s) => /^(0|[1-9]\d{0,2})$/.test(s) && Number(s) <= 255) &&
    ![0, 127].includes(Number(parts[0])) &&
    Number(parts[0]) < 224
  );
}

function addressError(
  values: string[],
  prefs: NetworkPrefs,
  adapters: Adapter[],
) {
  if (!values.length || !values.every(validIp)) return "IPv4 地址无效";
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
    return "已选网卡不可用";
  const match = selected ? matches.find((a) => a.id === selected) : matches[0];
  if (!match)
    return matches.length
      ? "目标匹配其他网卡，请检查所选网卡"
      : "跨网段，请确认双向可达";
  const overlap = !selected && matches.some((a) => a.id !== match.id);
  return (overlap ? "经 " : "同网段 ") + match.name + " /" + match.prefix;
}

export function NetworkAddresses({
  ip,
  setIp,
  disabled,
  save,
  feedback,
}: NetworkControls & {
  ip: string;
  setIp: (v: string) => void;
  feedback: (message: string, failed?: boolean) => void;
}) {
  const { refresh } = useSession.getState();
  const network = useSession((s) => s.network);
  const mode = useSession((s) => s.mode);
  const waiting = useSession((s) => s.waiting);
  const peers = useSession((s) => s.peers);
  const prefs = network?.prefs;
  const adapters = network?.interfaces ?? [];
  const discovered = Object.values(peers).filter((p) => p.online && !p.seat);
  async function add() {
    if (!prefs) return;
    const values = ip
      .trim()
      .split(/[\s,，、;；]+/u)
      .filter(Boolean);
    const issue = addressError(values, prefs, adapters);
    if (issue) {
      feedback(issue, true);
      return;
    }
    if (
      await save(
        { manual: [...prefs.manual, ...values] },
        mode === "lan" ? "已添加定向地址" : "连接局域网后生效",
      )
    )
      setIp("");
  }

  return (
    <div className="network-body addresses">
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
            disabled={disabled}
            onChange={(e) => {
              setIp(e.target.value);
              feedback("");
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
              feedback("");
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
      <p className="hint">多个 IP 用空格、逗号或换行分隔</p>
      <div className="network-heading address-heading">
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
      {!prefs?.manual.length && <p className="network-blank">暂无定向地址</p>}
      {prefs?.manual.map((addr) => {
        const peer = discovered.find((p) => p.addr === addr + ":2425");
        const old =
          !peer &&
          Object.values(peers).find(
            (p) =>
              !p.seat && !p.online && p.addr === addr + ":2425" && p.nwt_uid,
          );
        const moved = old && discovered.find((p) => p.nwt_uid === old.nwt_uid);
        const hint = moved
          ? "该设备现在位于 " + moved.addr.split(":")[0]
          : subnetHint(addr, adapters, prefs.adapter);
        return (
          <div className="network-row address-row" key={addr}>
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
                  ? [displayName(peer), discoveryLabel(peer)]
                      .filter(Boolean)
                      .join(" · ")
                  : peer.discovery_only
                    ? peer.native_profile
                      ? displayName(peer) + " · 仅名片"
                      : "仅发现 · 等待名片"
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
      {prefs && (
        <NetworkScan
          prefs={prefs}
          adapters={adapters}
          disabled={disabled}
          save={save}
          feedback={feedback}
        />
      )}
    </div>
  );
}
