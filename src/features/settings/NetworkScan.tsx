import { useMemo, useState } from "react";
import { Radar, Trash2 } from "lucide-react";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { networkApi } from "@/api/network";
import type { Adapter, NetworkPrefs } from "@/types/session";
import type { ScanFound } from "@/types/generated/ScanFound";
import { useSession } from "@/stores/session";
import type { NetworkControls } from "./NetworkPanel";

const MAX_SUBNETS = 8;

/** The /24 network address, as saved subnets are written. */
const slash24 = (addr: string) => addr.split(".").slice(0, 3).join(".") + ".0";

/** The /16 around the chosen adapter, or the first private one. */
function suggestion(adapters: Adapter[], selected: string) {
  const ip = (adapters.find((a) => a.id === selected) ?? adapters[0])?.ip;
  if (!ip) return "";
  const [a, b] = ip.split(".").map(Number);
  const private_ =
    a === 10 || (a === 172 && b >= 16 && b <= 31) || (a === 192 && b === 168);
  return private_ ? `${a}.${b}.0.0/16` : "";
}

export function NetworkScan({
  prefs,
  adapters,
  disabled,
  save,
  feedback,
}: NetworkControls & {
  prefs: NetworkPrefs;
  adapters: Adapter[];
  feedback: (message: string, failed?: boolean) => void;
}) {
  const peers = useSession((s) => s.peers);
  const [range, setRange] = useState(() => suggestion(adapters, prefs.adapter));
  const [progress, setProgress] = useState<[number, number] | null>(null);
  const [found, setFound] = useState<ScanFound[] | null>(null);
  const online = useMemo(() => {
    const count = new Map<string, number>();
    for (const p of Object.values(peers)) {
      if (!p.online || p.seat) continue;
      const net = slash24(p.addr);
      count.set(net, (count.get(net) ?? 0) + 1);
    }
    return count;
  }, [peers]);

  async function scan() {
    setFound(null);
    setProgress([0, 0]);
    feedback("");
    const stop = await networkApi.scanProgress((e) =>
      setProgress([e.payload.done, e.payload.total]),
    );
    try {
      setFound(await networkApi.scan({ range: range.trim() }));
    } catch (e) {
      feedback(String(e), true);
    } finally {
      stop();
      setProgress(null);
    }
  }
  function add(subnet: string) {
    if (prefs.subnets.length >= MAX_SUBNETS) {
      feedback(`最多保存 ${MAX_SUBNETS} 个定向网段`, true);
      return;
    }
    void save({ subnets: [...prefs.subnets, subnet] }, "已添加定向网段");
  }

  return (
    <div className="network-scan">
      <div className="network-heading address-heading">
        <strong>
          定向网段 · {prefs.subnets.length}/{MAX_SUBNETS}
        </strong>
      </div>
      {prefs.subnets.map((subnet) => {
        const here = online.get(subnet) ?? 0;
        return (
          <div className="network-row address-row" key={subnet}>
            <i data-active={here > 0} />
            <span className="min-w-0">{subnet}/24</span>
            <small>{here ? here + " 人在线" : "暂无在线"}</small>
            <Button
              size="icon-sm"
              variant="ghost"
              aria-label={"移除 " + subnet + "/24"}
              disabled={disabled}
              onClick={() =>
                void save(
                  { subnets: prefs.subnets.filter((v) => v !== subnet) },
                  "已移除定向网段",
                )
              }
            >
              <Trash2 />
            </Button>
          </div>
        );
      })}
      <form
        className="flex gap-2 mt-2"
        onSubmit={(e) => {
          e.preventDefault();
          if (progress) void networkApi.stopScan();
          else void scan();
        }}
      >
        <Input
          aria-label="扫描范围"
          value={range}
          disabled={disabled || !!progress}
          onChange={(e) => setRange(e.target.value)}
          placeholder="例如 192.168.0.0/16"
          autoComplete="off"
          spellCheck={false}
        />
        <Button
          type="submit"
          variant="outline"
          disabled={disabled || (!progress && !range.trim())}
        >
          <Radar />
          {progress ? "停止" : "扫描"}
        </Button>
      </form>
      <p className="hint" aria-live="polite">
        {progress
          ? progress[1]
            ? `正在扫描 ${progress[0]}/${progress[1]}`
            : "正在扫描…"
          : found
            ? found.length
              ? `找到 ${found.length} 个网段`
              : "没有找到其他网段的内网通"
            : "查找其他网段的内网通，/16 约需 5 分钟"}
      </p>
      {found?.map((f) => {
        const saved = prefs.subnets.includes(f.subnet);
        return (
          <div className="network-row address-row" key={f.subnet}>
            <i data-active />
            <span className="min-w-0">{f.subnet}/24</span>
            <small>{f.hosts.length} 台</small>
            <Button
              size="sm"
              variant="ghost"
              disabled={disabled || saved}
              onClick={() => add(f.subnet)}
            >
              {saved ? "已添加" : "添加"}
            </Button>
          </div>
        );
      })}
    </div>
  );
}
