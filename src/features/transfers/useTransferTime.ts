import { useEffect, useState } from "react";
import { useSession } from "@/stores/session";
import type { TransferRecord } from "@/types/session";

function nextDeadline(rows: TransferRecord[], now: number) {
  let next = Infinity;
  for (const row of rows) {
    const until = (row.item.group_share?.auto_until ?? 0) * 1000;
    if (until > now) next = Math.min(next, until);
  }
  return next;
}

// 自动重邀过期时不一定有新的传输事件。侧栏和会话只订阅最近的期限，
// 不因无关的进度变化刷新列表。文件页还需检查当前页加载的历史任务。
export function useTransferTime(source: "live" | TransferRecord[] | null) {
  const [tick, refresh] = useState(0);
  const now = Date.now();
  const live = useSession((s) =>
    source === "live" ? nextDeadline(s.transfers, now) : Infinity,
  );
  const next = Array.isArray(source) ? nextDeadline(source, now) : live;
  useEffect(() => {
    if (!Number.isFinite(next)) return;
    const timer = setTimeout(
      () => refresh((n) => n + 1),
      Math.max(10, next - Date.now() + 5),
    );
    return () => clearTimeout(timer);
  }, [next, tick]);
  return now;
}
