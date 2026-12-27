import { Select } from "@/components/ui/select";
import { useState, useEffect, useRef, useMemo } from "react";
import { invoke, isTauri } from "@tauri-apps/api/core";
import {
  Search,
  ArrowUpRight,
  ArrowDownLeft,
  Inbox,
  ImageIcon,
  Files,
} from "lucide-react";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import {
  DialogTitle,
  DialogHeader,
  DialogDescription,
} from "@/components/ui/dialog";
import type { TransferRecord } from "@/types/session";
import {
  useSession,
  activeRecord,
  groupRecipients,
  displayName,
  displayEndpoint,
} from "@/stores/session";
import { isImage } from "@/components/shared/ImagePreview";
import { wasInterrupted } from "@/lib/recovery";
import { Traffic } from "./TransferActivity";
import { FileCard, formatSize } from "./Transfers";
import { DeliveryInfo } from "@/features/groups/RoomActions";
import { usePendingFiles, PendingFiles } from "@/features/chat/PendingFiles";
import { TransferBatch, TransferTools, selectable } from "./TransferTools";

const statuses = {
  all: "全部",
  active: "进行中",
  waiting: "等待接收",
  offline: "等待上线",
  interrupted: "已中断",
  completed: "已完成",
  failed: "失败",
  cancelled: "已取消",
  rejected: "已拒绝",
};
type Status = keyof typeof statuses;
type Filter = {
  key?: string;
  status: Status;
  query: string;
  outgoing?: boolean;
  images: boolean;
};

function Archive({ filter }: { filter: Filter }) {
  const peers = useSession((s) => s.peers);
  const transfers = useSession((s) => s.transfers);
  const lastRecall = useSession((s) => s.lastRecall);
  const progressByMember = useSession((s) => s.progressByMember);
  const queue = usePendingFiles(filter);
  // SQLite removes recalled cards, but a page fetched before the recall
  // may still be in flight. Keep tombstones only for this open archive.
  const revoked = useRef(new Set<number>());
  const [picked, choose] = useState<string[] | null>(null);
  const [records, setRecords] = useState<TransferRecord[]>([]);
  useEffect(() => {
    if (lastRecall === undefined) return;
    revoked.current.add(lastRecall);
    setRecords((rows) => rows.filter((r) => r.id !== lastRecall));
  }, [lastRecall]);
  const [more, setMore] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const end = useRef(false);
  async function load(before?: number) {
    setBusy(true);
    setError("");
    try {
      const rows = await invoke<TransferRecord[]>("file_page", {
        filter: { ...filter, before },
      });
      if (!end.current) {
        const visible = rows.filter((r) => !revoked.current.has(r.id));
        setRecords((old) => (before ? [...old, ...visible] : visible));
        setMore(rows.length === 100);
      }
    } catch (e) {
      if (!end.current) setError(String(e));
    } finally {
      if (!end.current) setBusy(false);
    }
  }
  useEffect(() => {
    if (filter.status === "active" || !isTauri()) return;
    end.current = false;
    const timer = setTimeout(() => void load(), filter.query ? 180 : 0);
    return () => {
      clearTimeout(timer);
      end.current = true;
    };
  }, [filter]);
  // Apply journal events on top of stored records. Progress is deliberately
  // kept out of SQLite until a task reaches its terminal state.
  const rows = new Map<string, TransferRecord>();
  for (const r of records) rows.set(r.item.uid, r);
  for (const r of transfers) rows.set(r.item.uid, r);
  const shown = [...rows.values()]
    .filter((r) => {
      const { item: t, key } = r;
      if (
        (filter.key && key !== filter.key) ||
        (filter.outgoing !== undefined && filter.outgoing !== t.outgoing) ||
        (filter.images && !isImage(t)) ||
        !t.file.name.toLowerCase().includes(filter.query.toLowerCase())
      )
        return false;
      if (filter.status === "all") return true;
      if (filter.status === "active") return activeRecord(r);
      const members = groupRecipients(r);
      if (members.length) {
        if (filter.status === "completed")
          return members.every(
            (d) => d.status === "delivered" || d.status === "sent",
          );
        if (filter.status === "waiting")
          return members.some(
            (d) =>
              d.status === "pending" &&
              (!progressByMember[d.uid!] ||
                progressByMember[d.uid!].stage === "waiting"),
          );
        return members.some(
          (d) =>
            d.status === filter.status ||
            (filter.status === "failed" && d.status === "changed"),
        );
      }
      return (
        (filter.status === "interrupted" && wasInterrupted(t)) ||
        t.stage === filter.status ||
        (filter.status === "failed" && t.stage === "expired")
      );
    })
    .sort(
      (a, b) =>
        Number(activeRecord(b)) - Number(activeRecord(a)) || b.id - a.id,
    );
  return (
    <div className="archive-content">
      <TransferBatch
        scope={filter.status}
        rows={shown}
        picked={picked}
        choose={choose}
      />
      <div className="task-list">
        <PendingFiles queue={queue} />
        {shown.map((r) => {
          const { item, key, at } = r;
          const members = groupRecipients(r);
          const active = members.filter((d) =>
            ["queued", "pending"].includes(d.status),
          );
          const waiting = members.filter((d) => d.status === "offline").length;
          const failed = members.filter((d) =>
            ["failed", "interrupted", "changed"].includes(d.status),
          ).length;
          const live = active
            .map((d) => progressByMember[d.uid!])
            .filter((t) => t?.stage === "transferring");
          const speed = live.reduce(
            (sum, t) => sum + (t.paused ? 0 : (t.bps ?? 0)),
            0,
          );
          const done = members.reduce(
            (sum, d) =>
              sum +
              (d.status === "delivered"
                ? item.file.size
                : d.status === "pending"
                  ? (progressByMember[d.uid!]?.done ?? 0)
                  : 0),
            0,
          );
          return (
            <div key={item.uid}>
              <div className="task-peer">
                {picked !== null && (
                  <input
                    type="checkbox"
                    aria-label={"选择 " + item.file.name}
                    checked={picked.includes(item.uid)}
                    disabled={
                      !selectable(r, peers, filter.status, progressByMember) ||
                      (!picked.includes(item.uid) && picked.length >= 128)
                    }
                    onChange={(e) =>
                      choose(
                        e.target.checked
                          ? [...picked, item.uid]
                          : picked.filter((uid) => uid !== item.uid),
                      )
                    }
                  />
                )}

                {item.outgoing ? <ArrowUpRight /> : <ArrowDownLeft />}
                <span className="truncate">
                  {item.outgoing ? "发送给 " : "来自 "}
                  {peers[key] ? displayName(peers[key]) : "离线联系人"}
                </span>
                <time>
                  {new Date(at).toLocaleString("zh-CN", {
                    month: "numeric",
                    day: "numeric",
                    hour: "2-digit",
                    minute: "2-digit",
                  })}
                </time>
              </div>
              <FileCard compact thread={key} item={item} />
              {members.length > 0 && (
                <div className="group-task">
                  <div className="flex flex-wrap items-center gap-2">
                    <DeliveryInfo m={{ transfer: item, details: r.details }} />
                    {active.length > 0 && <span>{active.length} 人进行中</span>}
                    {waiting > 0 && <span>{waiting} 人等待上线</span>}
                    {failed > 0 && (
                      <span className="text-destructive">
                        {failed} 人需处理
                      </span>
                    )}
                    {speed > 0 && (
                      <span className="ml-auto tabular-nums">
                        {formatSize(speed)}/s
                      </span>
                    )}
                  </div>
                  {item.file.size > 0 && (
                    <progress
                      aria-label={item.file.name + " 群发送进度"}
                      max={item.file.size * members.length}
                      value={done}
                    />
                  )}
                </div>
              )}
            </div>
          );
        })}
        {!shown.length &&
          !queue.items.length &&
          !queue.error &&
          !busy &&
          !error && (
            <div className="empty-files">
              <Inbox />
              {filter.query
                ? "没有匹配的文件"
                : filter.status === "active"
                  ? "没有进行中的传输"
                  : "暂无文件传输记录"}
            </div>
          )}
        {error && (
          <p className="file-error" role="alert">
            {error}
          </p>
        )}
        {(more || busy || error) && (
          <Button
            className="self-center shrink-0"
            variant="outline"
            disabled={busy}
            onClick={() => load(records.at(-1)?.id)}
          >
            {busy ? "加载中…" : error ? "重试" : "加载更早文件"}
          </Button>
        )}
      </div>
    </div>
  );
}

export default function Transfers({
  thread,
  recovery,
}: {
  thread: string;
  recovery: boolean;
}) {
  const [status, setStatus] = useState<Status>(
    recovery ? "interrupted" : "all",
  );
  const [query, setQuery] = useState("");
  const [direction, setDirection] = useState("");
  const [images, setImages] = useState(false);
  const peer = useSession((s) => s.peers[thread]);
  const count = useSession(
    (s) =>
      s.transfers.filter(
        (r) => (!thread || r.key === thread) && activeRecord(r),
      ).length,
  );
  const filter = useMemo<Filter>(
    () => ({
      key: thread || undefined,
      status,
      query: query.trim(),
      outgoing: direction ? direction === "out" : undefined,
      images,
    }),
    [thread, status, query, direction, images],
  );
  return (
    <>
      <DialogHeader className="gap-1 pr-7">
        <div className="flex items-center justify-between flex-wrap gap-1">
          <DialogTitle className="flex items-center gap-2 truncate">
            <Files className="size-5 text-primary" />
            {thread ? "聊天文件" : "文件传输中心"}
          </DialogTitle>
          <TransferTools />
        </div>
        <DialogDescription className="truncate">
          {thread && peer
            ? displayName(peer) +
              " · " +
              (peer.seat ? "群聊" : displayEndpoint(peer))
            : "单聊、群附件与离线待发 · 点击群文件的发送人数查看成员详情。"}
        </DialogDescription>
        {count > 0 && <Traffic thread={thread} key={thread} />}
      </DialogHeader>
      <div className="archive-filters">
        <div className="archive-search">
          <label className="relative min-w-0 flex-1">
            <Search className="absolute left-2.5 top-2.5 size-4 text-muted-foreground" />
            <Input
              className="pl-8"
              type="search"
              placeholder="搜索文件名"
              aria-label="搜索文件名"
              value={query}
              onChange={(e) => setQuery(e.target.value)}
            />
          </label>
          <Select
            aria-label="传输方向"
            value={direction}
            onChange={(e) => setDirection(e.target.value)}
          >
            <option value="">全部方向</option>
            <option value="out">我发送的</option>
            <option value="in">我接收的</option>
          </Select>
          <Button
            variant={images ? "default" : "outline"}
            aria-pressed={images}
            size="sm"
            onClick={() => setImages(!images)}
          >
            <ImageIcon />
            图片
          </Button>
        </div>
        <div className="task-toggle">
          {(Object.keys(statuses) as Status[]).map((id) => (
            <button
              key={id}
              aria-pressed={status === id}
              onClick={() => setStatus(id)}
            >
              {statuses[id]}
              {id === "active" ? " (" + count + ")" : ""}
            </button>
          ))}
        </div>
      </div>
      <Archive key={JSON.stringify(filter)} filter={filter} />
    </>
  );
}
