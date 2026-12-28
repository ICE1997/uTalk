import {
  FolderOpen,
  CircleCheck,
  History,
  RotateCcw,
  Save,
} from "lucide-react";
import { Button } from "@/components/ui/button";
import type { Transfer } from "@/types/session";
import { useSession, inProgress } from "@/stores/session";
import { retainedHint } from "@/lib/recovery";
import { deliveredImage } from "@/lib/transferStatus";
import { TaskControls } from "./TaskControls";
import { ImagePreview, isImage } from "@/components/shared/ImagePreview";
import { formatSize, metrics } from "@/lib/fileSize";

import { RetryFile } from "./RetryFile";
import {
  canContinue,
  canReceiveAgain,
  fileKind,
  fileStatus,
} from "./fileStatus";
import { useFileCommand } from "./useFileCommand";
import { AcceptFile } from "./AcceptFile";
import { FileHints, FileProgress } from "./FileNotes";

export function FileCard({
  item,
  thread,
  compact = false,
}: {
  item: Transfer;
  thread: string;
  compact?: boolean;
}) {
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
  const online = useSession((s) => !!s.peers[thread]?.online);
  const pushAllowed = useSession(
    (s) =>
      !!s.peers[thread]?.online && !!s.peers[thread]?.native_info?.active_send,
  );
  const { busy, error, saved, run } = useFileCommand(item);
  const { stage, file, done, outgoing } = item;
  const groupUpload = outgoing && thread.startsWith("room:");
  const ask = stage === "waiting" && !outgoing;
  const delivered = compact && deliveredImage(item);
  const active = inProgress(item) && !delivered;
  // 内网通「主动发送」: the receiver takes the file without confirming.
  const canPush =
    pushAllowed &&
    !thread.startsWith("room:") &&
    outgoing &&
    stage === "waiting" &&
    !item.pushed &&
    !moved &&
    !item.group_share &&
    (item.folder || !file.image);
  const { label, imageConfirmed, unconfirmedGroupImage } = fileStatus(item);
  const image = isImage(item);
  const { Icon, kind } = fileKind(item);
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
          <span className="file-icon" data-kind={kind}>
            <Icon />
          </span>
        )}
        <div className="min-w-0 flex-1">
          <strong title={file.name} className="block truncate">
            {file.name}
          </strong>
          <div className="file-meta">
            {item.folder &&
              !!item.items &&
              !groupUpload &&
              (stage === "transferring"
                ? `${item.items_done ?? 0}/${item.items} 项 · `
                : !compact && `${item.items} 项 · `)}
            {!groupUpload &&
              stage === "transferring" &&
              formatSize(done) + " / "}
            {file.size
              ? formatSize(file.size)
              : // A transfer that ended before the size arrived has none to show.
                !["failed", "cancelled", "rejected", "expired"].includes(
                  stage,
                ) && "接收后显示大小"}
            <span>
              {/* Done needs no words: the check, with time and speed on hover. */}
              {!groupUpload && stage === "completed" ? (
                <span
                  role="img"
                  aria-label={label}
                  title={[label, item.elapsed_ms ? metrics(item) : ""]
                    .filter(Boolean)
                    .join(" · ")}
                >
                  <CircleCheck />
                </span>
              ) : groupUpload && !unconfirmedGroupImage ? (
                item.group_share?.ticket === null && !item.classic_document ? (
                  "逐人发送 · 单聊接收"
                ) : compact ? (
                  "群文件"
                ) : (
                  "群文件"
                )
              ) : (
                label
              )}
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
        {canPush && (
          <Button
            size="sm"
            variant="outline"
            disabled={busy}
            onClick={() => run("push_file")}
          >
            主动发送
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
        {!outgoing &&
          !active &&
          item.group_share &&
          (stage === "completed" ? (
            <Button
              variant="ghost"
              size="icon-sm"
              aria-label="再次接收"
              title="再次接收"
              disabled={busy}
              onClick={() => run("retry_group_file")}
            >
              <RotateCcw />
            </Button>
          ) : (
            <Button
              size="sm"
              variant="outline"
              disabled={busy}
              onClick={() => run("retry_group_file")}
            >
              {canContinue(item) ? "继续" : "重试接收"}
            </Button>
          ))}
        {!thread.startsWith("room:") && canReceiveAgain(item) && (
          <Button
            size="sm"
            variant="outline"
            disabled={busy || !online || moved}
            onClick={() => run("receive_again")}
          >
            重新接收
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
            <small>来自旧地址，需重新选择文件</small>
          ) : (
            <RetryFile item={item} thread={thread} />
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
          曾保留 {formatSize(retainedBefore)}，选原目录可续传
        </div>
      )}
      <FileProgress
        item={item}
        compact={compact}
        groupUpload={groupUpload}
        label={label}
      />
      <FileHints
        item={item}
        compact={compact}
        groupUpload={groupUpload}
        delivered={delivered}
      />
      {ask && <AcceptFile item={item} busy={busy} run={run} />}
      {unconfirmedGroupImage && (
        <p className="hint mt-1">无完整下载记录，对方可能已有缓存</p>
      )}
      {!compact &&
        imageConfirmed &&
        (stage === "waiting" || stage === "expired") && (
          <p className="hint mt-1">
            {stage === "waiting"
              ? "对方未请求原图，可能已有缓存"
              : "对方未请求原图，邀请已过期"}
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
