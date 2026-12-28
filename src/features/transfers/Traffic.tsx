import { useEffect, useEffectEvent, useState } from "react";
import { ArrowUpRight, ArrowDownLeft } from "lucide-react";
import type { TransferRecord, Transfer } from "@/types/session";
import { useSession, groupRecipients } from "@/stores/session";
import { formatSize } from "@/lib/fileSize";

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
