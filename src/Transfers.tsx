import { useState, useEffect, useRef } from "react";
import { invoke } from "@tauri-apps/api/core";
import {
  ArrowUpRight,
  ArrowDownLeft,
  FileText,
  FolderOpen,
  ImageIcon,
  Download,
  CircleCheck,
  Inbox,
} from "lucide-react";
import { Button } from "@/components/ui/button";
import {
  Dialog,
  DialogContent,
  DialogHeader,
  DialogDescription,
  DialogTitle,
} from "@/components/ui/dialog";
import { useSession, inProgress, displayName, type Transfer } from "./session";

export function formatSize(n: number) {
  const units = ["B", "KB", "MB", "GB", "TB", "PB"];
  let i = 0;
  while (n >= 1024 && i < units.length - 1) {
    n /= 1024;
    i++;
  }
  return Number(n.toFixed(i ? 1 : 0)) + " " + units[i];
}

function ImagePreview({ item }: { item: Transfer }) {
  const ref = useRef<HTMLButtonElement>(null);
  const [url, setUrl] = useState("");
  const [open, setOpen] = useState(false);
  useEffect(() => {
    if (!ref.current) return;
    let alive = true;
    const observer = new IntersectionObserver((entries) => {
      if (!entries.some((e) => e.isIntersecting)) return;
      observer.disconnect();
      invoke<string>("preview", { uid: item.uid })
        .then((data) => {
          if (alive) setUrl(data);
        })
        .catch(() => {
          if (alive) setUrl("error");
        });
    });
    observer.observe(ref.current);
    return () => {
      alive = false;
      observer.disconnect();
    };
  }, [item.uid]);
  if (url === "error") return null;
  return (
    <>
      <button
        ref={ref}
        disabled={!url}
        className="image-thumb"
        onClick={() => setOpen(true)}
        aria-label="放大图片"
      >
        {url ? (
          <img src={url} alt={item.file.name} onError={() => setUrl("error")} />
        ) : (
          <ImageIcon />
        )}
      </button>
      <Dialog open={open} onOpenChange={setOpen}>
        <DialogContent className="sm:max-w-[85vw]">
          <DialogHeader>
            <DialogTitle className="truncate pr-8">图片预览</DialogTitle>
            <DialogDescription className="truncate">
              {item.file.name}
            </DialogDescription>
          </DialogHeader>
          {url && (
            <img
              src={url}
              alt="图片预览"
              className="mx-auto max-h-[70vh] max-w-full object-contain"
            />
          )}
        </DialogContent>
      </Dialog>
    </>
  );
}

export function FileCard({
  item,
  compact = false,
}: {
  item: Transfer;
  compact?: boolean;
}) {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const { stage, file, done, outgoing } = item;
  const ask = stage === "waiting" && !outgoing;
  const percent = Math.min(99, Math.floor((100 * done) / file.size));
  const label = {
    queued: "排队中",
    waiting: outgoing ? "等待对方接收" : "等待接收",
    transferring: (outgoing ? "发送中" : "接收中") + " " + percent + "%",
    completed: outgoing ? "已发送" : "已保存",
    rejected: outgoing ? "对方已拒绝" : "已拒绝",
    expired: "已过期",
    cancelled: "已取消",
    failed: "传输失败",
  }[stage];
  const png = file.image || file.name.toLowerCase().endsWith(".png");
  const Icon = png ? ImageIcon : FileText;
  async function run(cmd: "accept_file" | "cancel_file" | "reveal") {
    if (busy) return;
    setBusy(true);
    setError("");
    try {
      await invoke(cmd, { uid: item.uid });
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
    }
  }
  return (
    <section className="file-card" data-stage={stage}>
      {!compact &&
        png &&
        file.size <= 16 * 1024 * 1024 &&
        stage === "completed" && <ImagePreview item={item} />}
      <div className="file-top">
        <span className="file-icon">
          <Icon />
        </span>
        <div className="min-w-0 flex-1">
          <strong title={file.name} className="block truncate">
            {file.name}
          </strong>
          <div className="file-meta">
            {stage === "transferring" && formatSize(done) + " / "}
            {formatSize(file.size)}
            <span>
              {stage === "completed" && <CircleCheck />}
              {label}
            </span>
          </div>
        </div>
        {stage === "completed" && (
          <Button
            variant="ghost"
            size="icon-sm"
            aria-label="显示文件位置"
            disabled={busy}
            title={item.path || "显示文件位置"}
            onClick={() => run("reveal")}
          >
            <FolderOpen />
          </Button>
        )}
      </div>
      {stage === "transferring" && (
        <progress max={file.size} value={done} aria-label={label} />
      )}
      {inProgress(item) && (
        <div className="file-actions">
          {ask && <span>保存到 下载 / uTalk</span>}
          <Button
            variant="ghost"
            disabled={busy}
            size="sm"
            onClick={() => run("cancel_file")}
          >
            {ask ? "拒绝" : "取消"}
          </Button>
          {ask && (
            <Button
              size="sm"
              disabled={busy}
              onClick={() => run("accept_file")}
            >
              <Download />
              接收
            </Button>
          )}
        </div>
      )}
      {(error || item.detail) && (
        <p className="file-error" role="status">
          {error || item.detail}
        </p>
      )}
    </section>
  );
}

export function Transfers() {
  const { transfers, peers } = useSession();
  const [active, setActive] = useState(false);
  const running = transfers.filter((r) => inProgress(r.item));
  const shown = active ? running : transfers.slice(0, 100);
  return (
    <>
      <DialogHeader>
        <DialogTitle>文件传输</DialogTitle>
        <DialogDescription>
          仅接收可信文件。接收后保存在「下载 / uTalk」。
        </DialogDescription>
      </DialogHeader>
      <div className="task-toggle">
        <Button
          size="sm"
          variant={active ? "ghost" : "default"}
          aria-pressed={!active}
          onClick={() => setActive(false)}
        >
          最近记录
        </Button>
        <Button
          size="sm"
          variant={active ? "default" : "ghost"}
          aria-pressed={active}
          onClick={() => setActive(true)}
        >
          进行中 ({running.length})
        </Button>
      </div>
      <div className="task-list">
        {!shown.length && (
          <div className="empty-files">
            <Inbox />
            {active ? "没有进行中的传输" : "暂无文件传输记录"}
          </div>
        )}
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
            <FileCard compact item={item} />
          </div>
        ))}
      </div>
    </>
  );
}
