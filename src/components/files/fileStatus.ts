import {
  FileArchive,
  FileSpreadsheet,
  FileText,
  Folder,
  ImageIcon,
} from "lucide-react";
import type { Transfer } from "@/types/session";
import { isImage } from "@/components/shared/ImagePreview";

/** The status line of a file card, and whether a picture's delivery is known. */
export function fileStatus(item: Transfer) {
  const { stage, file, done, outgoing } = item;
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
            ? item.pushed
              ? "已主动发送"
              : "等待对方接收"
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
  return { label, imageConfirmed, unconfirmedGroupImage };
}

/** An interrupted incoming group card that knows where its checkpoint is.
 * 继续 receives into that directory again (Transfer::continue_dir). */
export function canContinue(item: Transfer) {
  return (
    !item.outgoing &&
    !!item.group_share?.resume_dir &&
    (item.retained ?? 0) > 0 &&
    (item.stage === "failed" || item.stage === "cancelled")
  );
}

/** A failed incoming 内网通 image the card can receive again by itself. */
export function canReceiveAgain(item: Transfer) {
  return (
    !item.outgoing &&
    !item.folder &&
    item.file.image &&
    !item.group_share &&
    !!item.native_image &&
    (item.stage === "failed" || item.stage === "cancelled")
  );
}

/** Icon and colour key for a file card. */
export function fileKind(item: Transfer) {
  const { file } = item;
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
  const kind = item.folder
    ? "folder"
    : Icon === FileSpreadsheet
      ? "sheet"
      : Icon === FileArchive
        ? "archive"
        : Icon === FileText
          ? "document"
          : "other";
  return { Icon, kind };
}
