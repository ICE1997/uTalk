import type { Filter } from "@/types/transfers";
import { Select } from "@/components/ui/select";
import { useState, useMemo } from "react";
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
  groupRecipients,
  displayName,
  displayEndpoint,
} from "@/stores/session";
import { Traffic } from "./TransferActivity";
import { FileCard, formatSize } from "./Transfers";
import { DeliveryInfo } from "@/features/groups/RoomActions";
import { PendingFiles } from "@/features/chat/PendingFiles";
import {
  BATCH_LIMIT,
  TransferBatch,
  TransferTools,
  selectable,
} from "./TransferTools";

import { memberStatus, statuses, type Status } from "./transferStatus";
import { useTransferArchive } from "./useTransferArchive";

function Archive({
  filter,
  select,
}: {
  filter: Filter;
  select: (status: Status) => void;
}) {
  const archive = useTransferArchive(filter);
  return (
    <div className="archive-content">
      <div className="task-toggle" role="group" aria-label="传输状态">
        {(Object.keys(statuses) as Status[]).map((id) => (
          <button
            key={id}
            aria-pressed={filter.status === id}
            onClick={() => select(id)}
          >
            {statuses[id]}
            {archive.badge(id)}
          </button>
        ))}
      </div>
      <Results key={filter.status} filter={filter} archive={archive} />
    </div>
  );
}

function Results({
  filter,
  archive,
}: {
  filter: Filter;
  archive: ReturnType<typeof useTransferArchive>;
}) {
  const peers = useSession((s) => s.peers);
  const progressByMember = useSession((s) => s.progressByMember);
  const [selection, choose] = useState<string[]>([]);
  const { shown, pending: queue, now, more, busy, error, load } = archive;
  const available = shown.filter((r) =>
    selectable(r, peers, filter.status, progressByMember),
  );
  const ids = new Set(available.map((r) => r.item.uid));
  const picked = selection.filter((uid) => ids.has(uid));
  // 已完成或被撤回的选择不再占用 128 项上限，重新收到邀请也不自动勾选。
  if (picked.length !== selection.length) choose(picked);
  return (
    <>
      <Traffic rows={shown} />
      <TransferBatch
        scope={filter.status}
        available={available}
        picked={picked}
        choose={choose}
      />
      <div className="task-list">
        <PendingFiles queue={queue} />
        {shown.map((r) => {
          const { item, key, at } = r;
          const members = groupRecipients(r);
          const active = members.filter(
            (d) => d.status === "queued" || d.status === "pending",
          );
          const waiting = members.filter(
            (d) =>
              (d.status === "offline" || d.status === "interrupted") &&
              memberStatus(r, d, now) === "active",
          ).length;
          const failed = members.filter(
            (d) => memberStatus(r, d, now) === "attention",
          ).length;
          const live = active
            .map((d) => progressByMember[d.uid!])
            .filter((t) => t?.stage === "transferring" && !t.paused);
          const speed = live.reduce((sum, t) => sum + (t.bps ?? 0), 0);
          const done = members.reduce(
            (sum, d) =>
              sum +
              (d.status === "delivered" || d.status === "sent"
                ? item.file.size
                : d.status === "pending"
                  ? (progressByMember[d.uid!]?.done ?? 0)
                  : 0),
            0,
          );
          return (
            <div key={item.uid}>
              <div className="task-peer">
                {ids.has(item.uid) && (
                  <input
                    type="checkbox"
                    aria-label={"选择 " + item.file.name}
                    checked={picked.includes(item.uid)}
                    disabled={
                      !picked.includes(item.uid) && picked.length >= BATCH_LIMIT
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
                  {live.length > 0 && item.file.size > 0 && (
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
          !more &&
          !busy &&
          !error && (
            <div className="empty-files">
              <Inbox />
              {filter.query
                ? "没有匹配的文件"
                : filter.status === "active"
                  ? "没有进行中的传输"
                  : filter.status === "attention"
                    ? "没有待处理的文件"
                    : filter.status === "completed"
                      ? "暂无已完成的传输"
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
            onClick={() => void load()}
          >
            {busy ? "加载中…" : error ? "重试" : "加载更早文件"}
          </Button>
        )}
      </div>
    </>
  );
}

export default function Transfers({
  thread,
  recovery,
}: {
  thread: string;
  recovery: boolean;
}) {
  const [status, setStatus] = useState<Status>(recovery ? "attention" : "all");
  const [query, setQuery] = useState("");
  const [direction, setDirection] = useState("");
  const [images, setImages] = useState(false);
  const peer = useSession((s) => s.peers[thread]);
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
            {thread ? "聊天文件" : "文件传输"}
          </DialogTitle>
          <TransferTools />
        </div>
        {thread && peer && (
          <DialogDescription className="truncate">
            {displayName(peer)} · {peer.seat ? "群聊" : displayEndpoint(peer)}
          </DialogDescription>
        )}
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
      </div>
      <Archive
        key={JSON.stringify([
          filter.key,
          filter.outgoing,
          filter.query,
          filter.images,
        ])}
        filter={filter}
        select={setStatus}
      />
    </>
  );
}
