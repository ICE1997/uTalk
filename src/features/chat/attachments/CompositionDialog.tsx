import { Folder, FileText, Send } from "lucide-react";
import { FaceText } from "@/components/shared/FaceText";
import { Button } from "@/components/ui/button";
import {
  Dialog,
  DialogContent,
  DialogHeader,
  DialogTitle,
  DialogDescription,
  DialogFooter,
} from "@/components/ui/dialog";
import { formatSize } from "@/lib/fileSize";
import { displayName } from "@/stores/session";
import { canPicture } from "./attachmentMedia";
import type { Composition } from "./useComposition";

type DialogState = Composition["dialog"];

function MemberOptions({ dialog }: { dialog: DialogState }) {
  const {
    busy,
    individually,
    setIndividually,
    automatic,
    setAutomatic,
    remember,
    setRemember,
  } = dialog;
  return (
    <div className="rounded-md border px-3 py-2 text-left">
      <label className="flex items-center gap-2 text-sm font-medium">
        <input
          type="checkbox"
          disabled={busy}
          checked={individually}
          onChange={(e) => {
            setIndividually(e.target.checked);
            setAutomatic(false);
          }}
        />
        可靠传输 · 逐人发送，支持续传
      </label>
      <p className="hint mt-1">
        {individually
          ? "成员在单聊接收，邀请无法撤回"
          : "离线成员不补发，重试可能从头下载"}
      </p>
      {individually && (
        <label className="mt-2 flex items-center gap-2 text-sm">
          <input
            type="checkbox"
            disabled={busy}
            checked={automatic}
            onChange={(e) => setAutomatic(e.target.checked)}
          />
          24 小时内补发给离线成员（仅本次）
        </label>
      )}
      <label className="mt-2 flex items-center gap-2 text-sm">
        <input
          type="checkbox"
          disabled={busy}
          checked={remember}
          onChange={(e) => setRemember(e.target.checked)}
        />
        记住本群发送方式
      </label>
    </div>
  );
}

function ReviewList({ dialog }: { dialog: DialogState }) {
  const { confirm, busy, review } = dialog;
  if (!confirm) return null;
  return (
    <div className="draft-list compose-review">
      {confirm.map((item, i) =>
        item.kind === "text" ? (
          <p key={i}>
            <FaceText text={item.text} />
          </p>
        ) : (
          <div key={i} className="file-top">
            {item.url ? (
              <img className="review-image" src={item.url} alt="图片预览" />
            ) : (
              <span className="file-icon">
                {item.kind === "file" && item.items ? <Folder /> : <FileText />}
              </span>
            )}
            <div className="min-w-0 flex-1">
              <strong className="block wrap-anywhere">{item.name}</strong>
              <small>
                {item.kind === "file" && item.items
                  ? "文件夹 · " + item.items + " 项 · "
                  : ""}
                {formatSize(item.size)}
              </small>
            </div>
            {item.kind === "file" && canPicture(item) && !!item.url && (
              <label className="flex items-center gap-1 text-xs">
                <input
                  type="checkbox"
                  checked={!!item.picture}
                  disabled={busy}
                  onChange={(event) =>
                    review(
                      confirm.map((p, index) =>
                        index === i
                          ? { ...item, picture: event.target.checked }
                          : p,
                      ),
                    )
                  }
                />
                作为图片
              </label>
            )}
          </div>
        ),
      )}
    </div>
  );
}

export function CompositionDialog({ dialog }: { dialog: DialogState }) {
  const {
    contact,
    confirm,
    review,
    report,
    busy,
    canSend,
    error,
    media,
    hasFolder,
    memberOption,
    nativeRoom,
    waiting,
    send,
  } = dialog;
  return (
    <Dialog
      open={!!confirm}
      onOpenChange={(v) => {
        if (!v && !busy) {
          review(null);
          report("");
        }
      }}
    >
      {confirm && (
        <DialogContent className="batch-dialog">
          <DialogHeader>
            <DialogTitle>
              {confirm.length > 1
                ? "按顺序发送"
                : hasFolder
                  ? "发送文件夹"
                  : confirm[0].kind === "image"
                    ? "发送图片"
                    : "发送文件"}
            </DialogTitle>
            <DialogDescription className="truncate">
              发送给 {displayName(contact)} · {media.length} 个附件 ·{" "}
              {formatSize(media.reduce((n, p) => n + p.size, 0))}
            </DialogDescription>
            {hasFolder && (
              <p className="hint">
                包括隐藏文件和子目录。
                {!contact.fingerprint && "传输为明文。"}
              </p>
            )}
            {contact.seat && !memberOption && (
              <p className="hint">离线成员不补发</p>
            )}
            {memberOption && <MemberOptions dialog={dialog} />}
            {waiting && (
              <p className="hint">
                待发 24 小时，源文件变更则不发送。
                {contact.nwt_uid &&
                  !contact.fingerprint &&
                  "内网通身份未验证，勿发敏感内容。"}
              </p>
            )}
            {!waiting &&
              media.some((p) => p.kind === "image") &&
              !nativeRoom &&
              !contact.native_file_port &&
              !contact.clipboard && (
                <p className="hint">图片将作为 PNG 文件发送</p>
              )}
            {!waiting &&
              confirm.length > 1 &&
              (nativeRoom ||
                (!contact.seat &&
                  contact.native_chat &&
                  contact.native_file_port &&
                  !contact.fingerprint)) && (
                <p className="hint">
                  连续的文字和图片合为一条（最多 16 张图），文件单独发送
                </p>
              )}
          </DialogHeader>
          <ReviewList dialog={dialog} />
          {error && (
            <p role="alert" className="file-error">
              {error}
            </p>
          )}
          <DialogFooter>
            <Button
              variant="outline"
              disabled={busy}
              onClick={() => {
                review(null);
                report("");
              }}
            >
              返回编辑
            </Button>
            <Button disabled={busy || !canSend} onClick={send}>
              <Send />
              {busy ? "发送中…" : "确认发送"}
            </Button>
          </DialogFooter>
        </DialogContent>
      )}
    </Dialog>
  );
}
