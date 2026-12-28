import { History } from "lucide-react";
import type { Transfer } from "@/types/session";
import { isImage } from "@/components/shared/ImagePreview";
import { estimate, formatSize, metrics, reused } from "@/lib/fileSize";

/** Progress bar, speed and resume notes under a file card's top row. */
export function FileProgress({
  item,
  compact,
  groupUpload,
  label,
}: {
  item: Transfer;
  compact: boolean;
  groupUpload: boolean;
  label: string;
}) {
  const { stage, file, done, resumed = 0 } = item;
  const image = isImage(item);
  return (
    <>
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
    </>
  );
}

/** What can still be recovered after a failed or interrupted file. */
export function FileHints({
  item,
  compact,
  groupUpload,
  delivered,
}: {
  item: Transfer;
  compact: boolean;
  groupUpload: boolean;
  delivered: boolean;
}) {
  const { stage, outgoing, retained = 0 } = item;
  const image = isImage(item);
  return (
    <>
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
    </>
  );
}
