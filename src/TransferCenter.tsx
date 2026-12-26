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
import {
  useSession,
  inProgress,
  displayName,
  displayEndpoint,
  type TransferRecord,
} from "./session";
import { isImage } from "./ImagePreview";
import { wasInterrupted } from "./recovery";
import { Traffic } from "./TransferActivity";
import { FileCard } from "./Transfers";
import { TransferBatch, TransferTools, selectable } from "./TransferTools";

const statuses = {
  all: "全部",
  active: "进行中",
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
  const { peers, transfers, lastRecall } = useSession();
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
    .filter(
      ({ key, item: t }) =>
        (!filter.key || filter.key === key) &&
        (filter.outgoing === undefined || filter.outgoing === t.outgoing) &&
        (!filter.images || isImage(t)) &&
        t.file.name.toLowerCase().includes(filter.query.toLowerCase()) &&
        (filter.status === "all" ||
          (filter.status === "active"
            ? inProgress(t)
            : (filter.status === "interrupted" && wasInterrupted(t)) ||
              t.stage === filter.status ||
              (filter.status === "failed" && t.stage === "expired"))),
    )
    .sort((a, b) => b.id - a.id);
  return (
    <div className="archive-content">
      <TransferBatch rows={shown} picked={picked} choose={choose} />
      <div className="task-list">
        {shown.map(({ item, key, at, id }) => (
          <div key={item.uid}>
            <div className="task-peer">
              {picked !== null && (
                <input
                  type="checkbox"
                  aria-label={"选择 " + item.file.name}
                  checked={picked.includes(item.uid)}
                  disabled={
                    !selectable({ item, key, at, id }, peers) ||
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
          </div>
        ))}
        {!shown.length && !busy && !error && (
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
        (r) => (!thread || r.key === thread) && inProgress(r.item),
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
            : "可批量控制任务，恢复前请确认联系人和接收目录。"}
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
          <select
            aria-label="传输方向"
            value={direction}
            onChange={(e) => setDirection(e.target.value)}
          >
            <option value="">全部方向</option>
            <option value="out">我发送的</option>
            <option value="in">我接收的</option>
          </select>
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
