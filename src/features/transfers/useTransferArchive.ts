import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { isTauri } from "@tauri-apps/api/core";
import { transferApi } from "@/api/transfers";
import { useSession } from "@/stores/session";
import type { Filter } from "@/types/transfers";
import type { TransferRecord } from "@/types/session";
import { isImage } from "@/components/shared/ImagePreview";
import { usePendingFiles } from "@/features/chat/PendingFiles";
import { transferStatus, pendingStatus, type Status } from "./transferStatus";

type Page = { before?: number; more: boolean };

// 切换标签时共享已加载记录，各自保留游标。会话、方向、搜索或图片筛选变化时重新挂载。
function usePages(filter: Filter) {
  const lastRecall = useSession((s) => s.lastRecall);
  const revoked = useRef(new Set<number>());
  const [records, setRecords] = useState<TransferRecord[]>([]);
  const [pages, setPages] = useState<Partial<Record<Status, Page>>>({});
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const page = pages[filter.status];
  const serial = useRef(0);

  useEffect(() => {
    if (lastRecall === undefined) return;
    revoked.current.add(lastRecall);
    setRecords((rows) => rows.filter((r) => r.id !== lastRecall));
  }, [lastRecall]);

  const load = useCallback(async () => {
    const request = ++serial.current;
    setBusy(true);
    setError("");
    try {
      const rows = await transferApi.page({
        filter: { ...filter, before: page?.before },
      });
      if (request !== serial.current) return;
      const visible = rows.filter((r) => !revoked.current.has(r.id));
      setRecords((old) => {
        const byUid = new Map(old.map((r) => [r.item.uid, r]));
        for (const r of visible) byUid.set(r.item.uid, r);
        return [...byUid.values()];
      });
      setPages((old) => ({
        ...old,
        [filter.status]: { before: rows.at(-1)?.id, more: rows.length === 100 },
      }));
    } catch (e) {
      if (request === serial.current) setError(String(e));
    } finally {
      if (request === serial.current) setBusy(false);
    }
  }, [filter, page]);

  useEffect(() => {
    if (!isTauri()) return;
    setError("");
    setBusy(!page);
    if (page)
      return () => {
        serial.current++;
      };
    const timer = setTimeout(() => void load(), filter.query ? 180 : 0);
    return () => {
      clearTimeout(timer);
      serial.current++;
    };
  }, [load, page, filter.query]);
  return { records, pages, busy, error, load };
}

function useDeadline(rows: TransferRecord[]) {
  // 即使长时间没有收发事件，自动重邀到期后也要切到可手动处理的状态。
  const [tick, refresh] = useState(0);
  const now = Date.now();
  let next = Infinity;
  for (const row of rows) {
    const until = (row.item.group_share?.auto_until ?? 0) * 1000;
    if (until > now) next = Math.min(next, until);
  }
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

export function useTransferArchive(filter: Filter) {
  const { records, pages, ...requests } = usePages(filter);
  const live = useSession((s) => s.transfers);
  const queue = usePendingFiles(filter);
  const { key, outgoing, images, query, status } = filter;
  const rows = useMemo(() => {
    // 进度只在内存中更新，实时记录覆盖相同 uid 的存档。
    const byUid = new Map(records.map((r) => [r.item.uid, r]));
    for (const r of live) byUid.set(r.item.uid, r);
    const search = query.toLowerCase();
    return [...byUid.values()].filter(
      (r) =>
        (!key || key === r.key) &&
        (outgoing === undefined || outgoing === r.item.outgoing) &&
        (!images || isImage(r.item)) &&
        r.item.file.name.toLowerCase().includes(search),
    );
  }, [records, live, key, outgoing, images, query]);
  const now = useDeadline(rows);
  const counts = { active: 0, attention: 0 };
  const recent: TransferRecord[] = [];
  const history: TransferRecord[] = [];
  for (const row of rows) {
    const group = transferStatus(row, now);
    const open = group === "active" || group === "attention";
    if (open) counts[group]++;
    if (status !== "all" && status !== group) continue;
    (open ? recent : history).push(row);
  }
  const newest = (a: TransferRecord, b: TransferRecord) => b.id - a.id;
  const shown = [...recent.sort(newest), ...history.sort(newest)];
  for (const item of queue.items) {
    const group = pendingStatus(item);
    if (group === "active" || group === "attention") counts[group]++;
  }
  const pending = useMemo(
    () => ({
      ...queue,
      items:
        status === "all"
          ? queue.items
          : queue.items.filter((item) => pendingStatus(item) === status),
      error: status === "completed" ? "" : queue.error,
    }),
    [queue, status],
  );
  function badge(group: Status) {
    if ((group !== "active" && group !== "attention") || !counts[group])
      return "";
    const more = pages[group]?.more ?? pages.all?.more;
    return " (" + counts[group] + (more ? "+" : "") + ")";
  }
  return { shown, pending, now, badge, more: pages[status]?.more, ...requests };
}
