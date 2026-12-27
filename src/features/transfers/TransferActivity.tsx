import { outboxApi } from "@/api/outbox";
import { desktopEvents } from "@/api/events";
import { useEffect, useEffectEvent, useState } from "react";
import type { Item } from "@/types/outbox";
import { nextRefresh, orderedItems } from "@/features/chat/queueItems";
import { ArrowUpRight, ArrowDownLeft, History, Clock3 } from "lucide-react";
import { Button } from "@/components/ui/button";
import type { Contact, TransferRecord, Transfer } from "@/types/session";
import { useSession, groupRecipients } from "@/stores/session";
import { latestIssue } from "@/lib/recovery";
import { formatSize } from "./Transfers";

function sample(
  rows: TransferRecord[],
  progressByMember: Record<string, Transfer>,
) {
  let up = 0,
    down = 0,
    uploading = 0,
    downloading = 0;
  for (const r of rows) {
    const { item } = r;
    const group = groupRecipients(r);
    if (group.length) {
      for (const d of group) {
        if (d.status !== "pending" || !d.uid) continue;
        const t = progressByMember[d.uid];
        if (t?.stage === "transferring" && !t.paused) {
          uploading++;
          up += t.bps ?? 0;
        }
      }
      continue;
    }
    if (item.stage !== "transferring" || item.paused) continue;
    if (item.outgoing) {
      uploading++;
      up += item.bps ?? 0;
    } else {
      downloading++;
      down += item.bps ?? 0;
    }
  }
  return { up, down, uploading, downloading, total: uploading + downloading };
}
export function Traffic({ rows }: { rows: TransferRecord[] }) {
  const progress = useSession((s) => s.progressByMember);
  const current = sample(rows, progress);
  return current.total ? <TrafficChart current={current} /> : null;
}

function TrafficChart({ current }: { current: ReturnType<typeof sample> }) {
  const [samples, set] = useState(() => [current]);
  const record = useEffectEvent(() => {
    const next = current;
    set((s) => [...s.slice(-44), next]);
  });
  useEffect(() => {
    const timer = setInterval(() => record(), 1000);
    return () => clearInterval(timer);
  }, []);
  const now = samples.at(-1)!;
  const peak = Math.max(1, ...samples.flatMap((s) => [s.up, s.down]));
  return (
    <div className="traffic">
      <div>
        {now.uploading > 0 && (
          <span>
            <ArrowUpRight size={14} />
            发送 {formatSize(now.up)}/s
          </span>
        )}
        {now.downloading > 0 && (
          <span className="download-speed">
            <ArrowDownLeft size={14} />
            接收 {formatSize(now.down)}/s
          </span>
        )}
      </div>
      <svg
        role="img"
        aria-label="最近 45 秒实时传输速度"
        viewBox="-3 0 270 48"
        preserveAspectRatio="none"
      >
        <path
          d="M0 12H264 M0 24H264 M0 36H264"
          stroke="#d7e6e4"
          strokeDasharray="3 4"
        />
        {(["up", "down"] as const).map((k) => (
          <g
            key={k}
            display={
              (k === "up" ? now.uploading : now.downloading)
                ? undefined
                : "none"
            }
            color={k === "up" ? "#147e6f" : "#446fc1"}
          >
            <polyline
              points={samples
                .map(
                  (v, i) =>
                    (45 - samples.length + i) * 6 +
                    "," +
                    (44 - (40 * v[k]) / peak),
                )
                .join(" ")}
              fill="none"
              stroke="currentColor"
              strokeWidth={2}
              strokeLinejoin="round"
              vectorEffect="non-scaling-stroke"
            />
            <circle
              cx={264}
              cy={44 - (40 * now[k]) / peak}
              r={2.4}
              fill="currentColor"
            />
          </g>
        ))}
      </svg>
      <small>
        近 45 秒<br />
        {now.total} 项传输
      </small>
    </div>
  );
}

export function useQueuedItems(key?: string) {
  const [items, setItems] = useState<Item[]>([]);
  useEffect(() => {
    if (!key) {
      setItems([]);
      return;
    }
    let serial = 0;
    let active = true;
    let timer: number | undefined;
    const load = async () => {
      if (!active) return;
      const id = ++serial;
      const rows = await outboxApi.texts({ key }).catch(() => []);
      if (serial !== id) return;
      const items = orderedItems(rows.filter((row) => row.key === key));
      setItems(items);
      window.clearTimeout(timer);
      const delay = nextRefresh(items);
      if (delay != null) timer = window.setTimeout(load, delay);
    };
    const sub = desktopEvents.outbox((e) => {
      if (active && e.payload === key) void load();
    });
    void sub.then(load);
    return () => {
      active = false;
      serial++;
      window.clearTimeout(timer);
      void sub.then((off) => off());
    };
  }, [key]);
  return key ? items : [];
}

export function ContactHint({
  person,
  open,
  queue,
  items,
}: {
  person: Contact;
  open: () => void;
  queue: () => void;
  items: Item[];
}) {
  const attention = items.filter((i) =>
    ["manual", "changed", "failed", "unknown"].includes(i.state),
  );
  const issue = attention.find((i) => i.state !== "manual");
  if (attention.length)
    return (
      <div className="move-hint">
        <Clock3 size={16} />
        <span className="truncate">
          {issue?.state === "changed"
            ? issue.reply != null
              ? "待发引用或附件已失效"
              : "待发附件已变更或无法读取"
            : issue
              ? "有待发任务需要核对"
              : attention.length + " 项待手动发送"}
        </span>
        <Button size="sm" variant="outline" onClick={queue}>
          查看待发送
        </Button>
      </div>
    );
  return <RecoveryHint person={person} open={open} pending={items} />;
}

export function RecoveryHint({
  person,
  open,
  pending = [],
}: {
  pending?: Item[];
  person: Contact;
  open: () => void;
}) {
  const issue = useSession((s) => latestIssue(s.transfers, person));
  const [hidden, hide] = useState("");
  if (!issue || issue.item.uid === hidden) return null;
  const t = issue.item;
  if (
    t.outgoing &&
    pending.some(
      (i) =>
        i.file &&
        i.file.attempts > 0 &&
        ["waiting", "sending"].includes(i.state) &&
        i.body === t.file.name,
    )
  )
    return null;
  return (
    <div className="move-hint">
      <History size={16} />
      <span className="truncate" title={t.file.name}>
        {t.file.name} 曾中断 ·{" "}
        {t.outgoing
          ? t.folder
            ? "请重新选择原文件夹"
            : "可确认后重发邀请"
          : "请对方重发邀请，接收时选择原目录"}
      </span>
      <Button size="sm" variant="outline" onClick={open}>
        查看中断记录
      </Button>
      <Button size="sm" variant="ghost" onClick={() => hide(t.uid)}>
        知道了
      </Button>
    </div>
  );
}
