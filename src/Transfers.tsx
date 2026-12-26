import { useState, useEffect, useRef, useMemo } from "react";
import { invoke, isTauri } from "@tauri-apps/api/core";
import {
  ArrowUpRight,
  ArrowDownLeft,
  FileText,
  FolderOpen,
  Folder,
  ImageIcon,
  Download,
  CircleCheck,
  Inbox,
  RotateCcw,
  History,
  Save,
  Search,
  FileArchive,
  FileSpreadsheet,
  Files,
} from "lucide-react";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import {
  Dialog,
  DialogContent,
  DialogHeader,
  DialogDescription,
  DialogTitle,
  DialogFooter,
} from "@/components/ui/dialog";
import {
  useSession,
  inProgress,
  canFiles,
  displayName,
  displayEndpoint,
  type Transfer,
  type TransferRecord,
} from "./session";
import { ImagePreview, isImage } from "./ImagePreview";

export function formatSize(n: number) {
  const units = ["B", "KB", "MB", "GB", "TB", "PB"];
  let i = 0;
  while (n >= 1024 && i < units.length - 1) {
    n /= 1024;
    i++;
  }
  return Number(n.toFixed(i ? 1 : 0)) + " " + units[i];
}

function estimate(left: number, bps: number) {
  if (!bps) return "正在计算速度…";
  const seconds = Math.max(1, Math.ceil(left / bps));
  const duration =
    seconds < 60
      ? seconds + " 秒"
      : seconds < 3600
        ? Math.ceil(seconds / 60) + " 分钟"
        : (seconds / 3600).toFixed(1) + " 小时";
  return formatSize(bps) + "/s · 约剩 " + duration;
}

function Retry({ item, thread }: { item: Transfer; thread: string }) {
  const peer = useSession((s) => s.peers[thread]);
  const [open, setOpen] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  async function retry() {
    setBusy(true);
    try {
      await invoke("retry_file", { key: thread, uid: item.uid });
      setOpen(false);
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
    }
  }
  return (
    <>
      <Button
        size="sm"
        variant="outline"
        disabled={!(peer?.online && canFiles(peer) && !peer.changed)}
        title={
          peer?.online && canFiles(peer) && !peer.changed
            ? "重新发送"
            : "对方上线后可重发"
        }
        onClick={() => {
          setOpen(true);
          setError("");
        }}
      >
        <RotateCcw />
        重新发送
      </Button>
      <Dialog
        open={open}
        onOpenChange={(v) => {
          if (!busy) setOpen(v);
        }}
      >
        <DialogContent className="grid-cols-[minmax(0,1fr)]">
          <DialogHeader>
            <DialogTitle>重新发送文件</DialogTitle>
            <DialogDescription className="wrap-anywhere">
              {peer?.online && canFiles(peer) && !peer.changed
                ? "将向 " +
                  displayName(peer) +
                  " 重新发送文件邀请，原记录会保留。"
                : "原联系人已离线"}
            </DialogDescription>
          </DialogHeader>
          <strong className="wrap-anywhere">
            {item.file.name} · {formatSize(item.file.size)}
          </strong>
          {error && (
            <p role="alert" className="file-error">
              {error}
            </p>
          )}
          <DialogFooter>
            <Button
              variant="outline"
              disabled={busy}
              onClick={() => setOpen(false)}
            >
              取消
            </Button>
            <Button
              disabled={
                busy || !(peer?.online && canFiles(peer) && !peer.changed)
              }
              onClick={retry}
            >
              确认重发
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>
    </>
  );
}

export function FileCard({
  item,
  thread,
  compact = false,
}: {
  item: Transfer;
  thread: string;
  compact?: boolean;
}) {
  const directory = useSession((s) => s.directory);
  const [collision, setCollision] = useState("rename");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const [saved, setSaved] = useState("");
  const { stage, file, done, outgoing, resumed = 0, retained = 0 } = item;
  const groupUpload = outgoing && thread.startsWith("room:");
  const ask = stage === "waiting" && !outgoing;
  const active = inProgress(item);
  const percent = file.size
    ? " " + Math.min(99, Math.floor((100 * done) / file.size)) + "%"
    : "";
  const imageConfirmed = outgoing && file.image && item.image_acknowledged;
  const label = {
    queued: "排队中",
    waiting: imageConfirmed
      ? "图片消息已送达"
      : outgoing
        ? "等待对方接收"
        : "等待接收",
    transferring:
      (item.paused ? "已暂停" : outgoing ? "发送中" : "接收中") + percent,
    completed: outgoing ? "已发送" : "已保存",
    rejected: outgoing ? "对方已拒绝" : "已拒绝",
    expired: imageConfirmed ? "图片消息已送达" : "已过期",
    cancelled: item.interrupted ? "已中断" : "已取消",
    failed: "传输失败",
  }[stage];
  const image = isImage(item);
  const Icon = item.folder
    ? Folder
    : image
      ? ImageIcon
      : /\.(zip|7z|rar|tar|gz)$/i.test(file.name)
        ? FileArchive
        : /\.(xlsx?|csv)$/i.test(file.name)
          ? FileSpreadsheet
          : FileText;
  async function run(
    cmd:
      | "accept_file"
      | "pause_file"
      | "cancel_file"
      | "reveal"
      | "save_copy"
      | "retry_group_file",
    saveAs = false,
  ) {
    if (busy) return;
    setBusy(true);
    setError("");
    setSaved("");
    try {
      const path = await invoke<string | null>(cmd, {
        uid: item.uid,
        ...(cmd === "accept_file" ? { collision } : {}),
        ...(cmd === "pause_file" ? { paused: !item.paused } : {}),
        ...(saveAs ? { saveAs } : {}),
      });
      if (cmd === "save_copy" && path) setSaved(path);
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
    }
  }
  const preview =
    image && file.size <= 16 * 1024 * 1024 && stage === "completed";
  return (
    <section className="file-card" data-stage={stage}>
      {preview && !compact && <ImagePreview item={item} />}
      <div className="file-top">
        {preview && compact ? (
          <ImagePreview item={item} compact />
        ) : (
          <span
            className="file-icon"
            data-kind={
              item.folder
                ? "folder"
                : Icon === FileArchive
                  ? "archive"
                  : Icon === FileText
                    ? "document"
                    : "other"
            }
          >
            <Icon />
          </span>
        )}
        <div className="min-w-0 flex-1">
          <strong title={file.name} className="block truncate">
            {file.name}
          </strong>
          <div className="file-meta">
            {item.folder && "文件夹 · "}
            {item.folder &&
              !!item.items &&
              !groupUpload &&
              `${item.items_done ?? 0}/${item.items} 项 · `}
            {!groupUpload &&
              stage === "transferring" &&
              formatSize(done) + " / "}
            {file.size ? formatSize(file.size) : "接收后显示大小"}
            <span>
              {!groupUpload && stage === "completed" && <CircleCheck />}
              {groupUpload ? "群文件 · 详见消息回执" : label}
            </span>
          </div>
        </div>
        {stage === "transferring" && !groupUpload && (
          <Button
            size="sm"
            variant="outline"
            disabled={busy}
            onClick={() => run("pause_file")}
          >
            {item.paused ? "继续" : "暂停"}
          </Button>
        )}
        {active && !ask && !groupUpload && (
          <Button
            variant="ghost"
            disabled={busy}
            size="sm"
            onClick={() => run("cancel_file")}
          >
            取消
          </Button>
        )}
        {!outgoing && !active && item.group_share && (
          <Button
            size="sm"
            variant="outline"
            disabled={busy}
            onClick={() => run("retry_group_file")}
          >
            {stage === "completed" ? "再次接收" : "重试接收"}
          </Button>
        )}
        {!thread.startsWith("room:") &&
          !active &&
          !item.folder &&
          outgoing &&
          stage !== "completed" && <Retry item={item} thread={thread} />}
        {stage === "completed" && (
          <>
            {!item.folder && (
              <Button
                variant="ghost"
                size="icon-sm"
                aria-label="另存为"
                disabled={busy}
                title="另存为"
                onClick={() => run("save_copy")}
              >
                <Save />
              </Button>
            )}
            <Button
              variant="ghost"
              size="icon-sm"
              aria-label={item.folder ? "显示文件夹位置" : "显示文件位置"}
              disabled={busy}
              title={item.path || "显示文件位置"}
              onClick={() => run("reveal")}
            >
              <FolderOpen />
            </Button>
          </>
        )}
      </div>
      {!groupUpload && stage === "transferring" && (
        <>
          <progress
            max={file.size || undefined}
            value={file.size ? done : undefined}
            aria-label={label}
          />
          <div className="file-speed">
            {item.paused
              ? "已暂停读写，长时间暂停可能导致对方超时"
              : file.size
                ? estimate(file.size - done, item.bps ?? 0)
                : "正在校验图片"}
          </div>
        </>
      )}
      {!groupUpload &&
        resumed > 0 &&
        (stage === "completed" || stage === "transferring") && (
          <div className="file-resume">
            <History aria-hidden="true" size={13} />
            {stage === "completed" ? "已续传" : "续传中"} · 沿用{" "}
            {formatSize(resumed)}
          </div>
        )}
      {!outgoing &&
        (stage === "failed" || item.interrupted) &&
        retained > 0 && (
          <div className="file-resume">
            <History aria-hidden="true" size={13} />
            <span>
              已保留 {formatSize(retained)}，
              {item.group_share ? "重试接收时" : "重发后"}
              选原目录，校验通过后续传。
            </span>
          </div>
        )}
      {outgoing && !groupUpload && item.folder && stage === "failed" && (
        <p className="hint mt-1">
          重新选择原文件夹发送，对方可在原目录尝试续传。
        </p>
      )}
      {item.interrupted && !retained && (
        <p className="hint mt-1">
          {outgoing
            ? "上次会话已结束，请重新选择原文件或文件夹发送。"
            : item.group_share
              ? "上次接收已中断。发送方仍在线且分享有效时，可从原卡片重试。"
              : "上次接收已中断，请对方重新发送，再选择原接收目录。"}
          {!outgoing && !image && " 此次未记录可用断点，可能需要从头接收。"}
        </p>
      )}
      {ask && (
        <div className="file-actions">
          <span title={directory} className="truncate">
            {collision === "replace"
              ? "将在保存窗口中选择目标并确认覆盖"
              : "保存到 " + directory}
          </span>
          <select
            disabled={busy}
            aria-label="同名处理"
            value={collision}
            onChange={(e) => setCollision(e.target.value)}
          >
            <option value="rename">同名自动改名</option>
            <option value="skip">同名跳过</option>
            {!item.folder && <option value="replace">确认后覆盖</option>}
          </select>
          <Button
            variant="ghost"
            disabled={busy}
            size="sm"
            onClick={() => run("cancel_file")}
          >
            拒绝
          </Button>
          {collision !== "replace" && (
            <Button
              variant="outline"
              size="sm"
              disabled={busy}
              onClick={() => run("accept_file", true)}
            >
              {item.folder ? "选目录" : "另存为"}
            </Button>
          )}
          <Button size="sm" disabled={busy} onClick={() => run("accept_file")}>
            <Download />
            {collision === "replace" ? "选择文件…" : "接收"}
          </Button>
        </div>
      )}
      {imageConfirmed && (stage === "waiting" || stage === "expired") && (
        <p className="hint mt-1">
          {stage === "waiting"
            ? "对方尚未请求原图，可能已有缓存。"
            : "对方未请求原图，下载邀请已过期。"}
        </p>
      )}
      {(error || item.detail) && (
        <p className="file-error" role="status">
          {error || item.detail}
        </p>
      )}
      {saved && (
        <p className="hint wrap-anywhere mt-1" role="status">
          已另存到 {saved}
        </p>
      )}
    </section>
  );
}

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
  const { peers, transfers } = useSession();
  const [records, setRecords] = useState<TransferRecord[]>([]);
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
        setRecords((old) => (before ? [...old, ...rows] : rows));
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
            : (filter.status === "interrupted" && t.interrupted) ||
              t.stage === filter.status ||
              (filter.status === "failed" && t.stage === "expired"))),
    )
    .sort((a, b) => b.id - a.id);
  return (
    <div className="task-list">
      {shown.map(({ item, key, at }) => (
        <div key={item.uid}>
          <div className="task-peer">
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
  );
}

export function Transfers({ thread }: { thread: string }) {
  const [status, setStatus] = useState<Status>("all");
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
        <DialogTitle className="flex items-center gap-2 truncate">
          <Files className="size-5 text-primary" />
          {thread ? "聊天文件" : "文件传输中心"}
        </DialogTitle>
        <DialogDescription className="truncate">
          {thread && peer
            ? displayName(peer) +
              " · " +
              (peer.seat ? "群聊" : displayEndpoint(peer))
            : "最多同时传输 3 个文件，请只接收可信附件。"}
        </DialogDescription>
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
