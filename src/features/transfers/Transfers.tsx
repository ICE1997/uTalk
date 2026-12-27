import { transferApi } from "@/api/transfers";
import { Select } from "@/components/ui/select";
import { useState } from "react";
import {
  FileText,
  FolderOpen,
  Folder,
  ImageIcon,
  Download,
  CircleCheck,
  RotateCcw,
  History,
  Save,
  FileArchive,
  FileSpreadsheet,
} from "lucide-react";
import { Button } from "@/components/ui/button";
import {
  Dialog,
  DialogContent,
  DialogHeader,
  DialogDescription,
  DialogTitle,
  DialogFooter,
} from "@/components/ui/dialog";
import type { Transfer } from "@/types/session";
import {
  useSession,
  inProgress,
  canFiles,
  displayName,
} from "@/stores/session";
import { retainedHint } from "@/lib/recovery";
import { deliveredImage } from "./transferStatus";
import { TaskControls } from "./TaskControls";
import { ImagePreview, isImage } from "@/components/shared/ImagePreview";

export function formatSize(n: number) {
  const units = ["B", "KB", "MB", "GB", "TB", "PB"];
  let i = 0;
  while (n >= 1024 && i < units.length - 1) {
    n /= 1024;
    i++;
  }
  return Number(n.toFixed(i ? 1 : 0)) + " " + units[i];
}

export function reused(bytes: number, total: number) {
  const part = (100 * bytes) / total;
  if (!total || bytes > total) return formatSize(bytes);
  const percent = part > 0 && part < 1 ? "<1" : Math.floor(part);
  return formatSize(bytes) + "（" + percent + "%）";
}

export function metrics(
  item: Pick<Transfer, "done" | "resumed" | "elapsed_ms">,
) {
  const ms = item.elapsed_ms ?? 0;
  if (!ms) return "";
  const elapsed =
    ms < 1000
      ? "<1 秒"
      : ms < 60000
        ? Math.floor(ms / 1000) + " 秒"
        : Math.floor(ms / 60000) +
          " 分 " +
          Math.floor((ms / 1000) % 60) +
          " 秒";
  const average = ((item.done - (item.resumed ?? 0)) * 1000) / ms;
  return (
    "耗时 " +
    elapsed +
    (average > 0 ? " · 平均 " + formatSize(average) + "/s" : "")
  );
}

export function estimate(left: number, bps: number) {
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
      await transferApi.retry({ key: thread, uid: item.uid });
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
  const retainedBefore = useSession((s) =>
    retainedHint(s.transfers, thread, item),
  );
  const moved = useSession(
    (s) =>
      !!(
        thread.startsWith("nwt:") &&
        item.addr &&
        s.peers[thread]?.addr !== item.addr
      ),
  );
  const [collision, setCollision] = useState("rename");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const [saved, setSaved] = useState("");
  const { stage, file, done, outgoing, resumed = 0, retained = 0 } = item;
  const groupUpload = outgoing && thread.startsWith("room:");
  const ask = stage === "waiting" && !outgoing;
  const delivered = compact && deliveredImage(item);
  const active = inProgress(item) && !delivered;
  const percent = file.size
    ? " " + Math.min(99, Math.floor((100 * done) / file.size)) + "%"
    : "";
  const imageConfirmed = outgoing && file.image && item.image_acknowledged;
  const unconfirmedGroupImage =
    outgoing &&
    file.image &&
    item.classic_document &&
    !imageConfirmed &&
    done === 0 &&
    (stage === "waiting" ||
      stage === "expired" ||
      (stage === "cancelled" && item.interrupted));
  const label = unconfirmedGroupImage
    ? "图片已发出，未确认下载"
    : {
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
        cancelled: item.interrupted
          ? imageConfirmed && !done
            ? "图片消息已送达"
            : "已中断"
          : "已取消",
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
      const uid = item.uid;
      switch (cmd) {
        case "accept_file":
          await transferApi.accept({
            uid,
            collision,
            ...(saveAs ? { saveAs } : {}),
          });
          break;
        case "pause_file":
          await transferApi.pause({ uid, paused: !item.paused });
          break;
        case "cancel_file":
          await transferApi.cancel({ uid });
          break;
        case "retry_group_file":
          await transferApi.retryGroupFile({ uid });
          break;
        case "reveal":
          await transferApi.reveal({ uid });
          break;
        case "save_copy": {
          const savedPath = await transferApi.saveCopy({ uid });
          if (savedPath) setSaved(savedPath);
          break;
        }
      }
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
    }
  }
  const preview =
    image && file.size <= 16 * 1024 * 1024 && stage === "completed";
  return (
    <section
      className="file-card"
      data-stage={stage}
      data-photo={preview && !compact}
    >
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
                : Icon === FileSpreadsheet
                  ? "sheet"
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
              (!compact || stage === "transferring") &&
              !!item.items &&
              !groupUpload &&
              `${item.items_done ?? 0}/${item.items} 项 · `}
            {!groupUpload &&
              stage === "transferring" &&
              formatSize(done) + " / "}
            {file.size ? formatSize(file.size) : "接收后显示大小"}
            <span>
              {!groupUpload && stage === "completed" && <CircleCheck />}
              {groupUpload && !unconfirmedGroupImage
                ? item.group_share?.ticket === null && !item.classic_document
                  ? "逐人发送 · 单聊接收"
                  : compact
                    ? "群文件"
                    : "群文件 · 详见消息回执"
                : label}
            </span>
          </div>
        </div>
        {compact && !groupUpload && active && <TaskControls item={item} />}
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
          !item.outbox_managed &&
          !delivered &&
          outgoing &&
          stage !== "completed" &&
          (moved ? (
            <small>来自旧地址，请重新选择文件</small>
          ) : (
            <Retry item={item} thread={thread} />
          ))}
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
      {retainedBefore > 0 && (
        <div className="file-resume">
          <History size={13} />
          曾保留 {formatSize(retainedBefore)}，选原目录接收时将校验断点
        </div>
      )}
      {!groupUpload &&
        stage === "transferring" &&
        !(compact && item.paused) && (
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
                  : item.folder
                    ? "正在读取文件夹清单"
                    : file.image
                      ? "正在校验图片"
                      : "正在读取文件信息"}
            </div>
          </>
        )}
      {!compact && !groupUpload && !!item.elapsed_ms && (
        <div className="file-speed">
          {metrics(item)}
          {stage === "completed" &&
            !resumed &&
            !image &&
            (item.group_share?.repeated ? " · 从头重传" : " · 完整传输")}
        </div>
      )}
      {!groupUpload &&
        resumed > 0 &&
        (stage === "completed" || stage === "transferring") && (
          <div className="file-resume">
            <History aria-hidden="true" size={13} />
            {stage === "completed" ? "已续传" : "续传中"} · 沿用{" "}
            {item.group_share
              ? reused(resumed, file.size)
              : formatSize(resumed)}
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
      {item.interrupted &&
        !retained &&
        !item.outbox_managed &&
        !delivered &&
        (!compact ||
          (outgoing && item.folder) ||
          (!outgoing && !item.group_share)) && (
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
          <Select
            disabled={busy}
            aria-label="同名处理"
            value={collision}
            onChange={(e) => setCollision(e.target.value)}
          >
            <option value="rename">同名自动改名</option>
            <option value="skip">同名跳过</option>
            {!item.folder && <option value="replace">确认后覆盖</option>}
          </Select>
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
      {unconfirmedGroupImage && (
        <p className="hint mt-1">对方可能已有缓存，当前没有完整下载记录。</p>
      )}
      {!compact &&
        imageConfirmed &&
        (stage === "waiting" || stage === "expired") && (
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
