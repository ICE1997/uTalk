import { useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import type { Item } from "@/features/chat/Outbox";
import { ArrowUpRight, ArrowDownLeft, History, Clock3 } from "lucide-react";
import { Button } from "@/components/ui/button";
import type { Contact } from "@/types/session";
import { useSession, groupRecipients } from "@/stores/session";
import { latestIssue } from "@/lib/recovery";
import { formatSize } from "./Transfers";

function sample(thread: string) {
  let up = 0,
    down = 0,
    total = 0,
    waiting = 0;
  const { transfers, progressByMember } = useSession.getState();
  for (const r of transfers) {
    const { item, key } = r;
    if (thread && thread !== key) continue;
    const group = groupRecipients(r);
    if (group.length) {
      for (const d of group) {
        if (d.status !== "pending" || !d.uid) continue;
        const t = progressByMember[d.uid];
        if (t?.stage === "transferring") {
          total++;
          if (!t.paused) up += t.bps ?? 0;
        } else if (!t || t.stage === "waiting") waiting++;
      }
      continue;
    }
    if (item.stage === "waiting" && !item.outgoing) waiting++;
    if (item.stage !== "transferring") continue;
    total++;
    if (item.paused) continue;
    if (item.outgoing) up += item.bps ?? 0;
    else down += item.bps ?? 0;
  }
  return { up, down, total, waiting };
}
export function Traffic({ thread }: { thread: string }) {
  const [samples, set] = useState(() => [sample(thread)]);
  useEffect(() => {
    const timer = setInterval(() => {
      const next = sample(thread);
      set((s) => [...s.slice(-44), next]);
    }, 1000);
    return () => clearInterval(timer);
  }, [thread]);
  const now = samples.at(-1)!;
  const peak = Math.max(1, ...samples.flatMap((s) => [s.up, s.down]));
  return (
    <div className="traffic">
      <div>
        <span>
          <ArrowUpRight size={14} />
          发送 {formatSize(now.up)}/s
        </span>
        <span>
          <ArrowDownLeft size={14} />
          接收 {formatSize(now.down)}/s
        </span>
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
          <g key={k} color={k === "up" ? "#147e6f" : "#446fc1"}>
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
        {now.total} 项传输 · {now.waiting} 项待收
      </small>
    </div>
  );
}

export function useQueuedItems(key?: string) {
  const [items, setItems] = useState<Item[]>([]);
  useEffect(() => {
    if (!key) return;
    let serial = 0;
    let active = true;
    let timer: number | undefined;
    const load = async () => {
      if (!active) return;
      const id = ++serial;
      const rows = await invoke<Item[]>("queued_texts", { key }).catch(
        () => [],
      );
      if (serial !== id) return;
      setItems(rows);
      window.clearTimeout(timer);
      const next = Math.min(
        ...rows
          .filter((i) => ["manual", "waiting", "failed"].includes(i.state))
          .map((i) => i.expires ?? Infinity),
      );
      if (Number.isFinite(next))
        timer = window.setTimeout(
          load,
          Math.max(1000, next * 1000 - Date.now() + 100),
        );
    };
    const sub = listen<string>("utalk-outbox", (e) => {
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
            ? "待发附件已变更或无法读取"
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
