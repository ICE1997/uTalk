import { Folder, FileText, Send } from "lucide-react";
import { Button } from "@/components/ui/button";
import {
  Dialog,
  DialogContent,
  DialogHeader,
  DialogTitle,
  DialogDescription,
  DialogFooter,
} from "@/components/ui/dialog";
import { formatSize } from "@/features/transfers/Transfers";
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
        可靠传输 · 逐人发送文件和文件夹，支持经典版续传
      </label>
      <p className="hint mt-1">
        {individually
          ? "成员在单聊接收，邀请无法撤回。文字和图片仍发到群里。默认仅发给在线成员。"
          : "发送群文件卡片，离线成员不会自动补发。经典版重试可能从头下载。"}
      </p>
      {individually && (
        <label className="mt-2 flex items-center gap-2 text-sm">
          <input
            type="checkbox"
            disabled={busy}
            checked={automatic}
            onChange={(e) => setAutomatic(e.target.checked)}
          />
          仅本次，24 小时内自动补发给离线或断线成员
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
          <p key={i}>{item.text}</p>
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
                将发送文件夹内的全部内容，包括隐藏文件和子目录。
                {!contact.fingerprint && "内网通原生传输为明文。"}
              </p>
            )}
            {contact.seat && !memberOption && (
              <p className="hint">
                仅向当前在线且支持接收的群成员发送，离线成员不会补发。
              </p>
            )}
            {memberOption && <MemberOptions dialog={dialog} />}
            {waiting && (
              <p className="hint">
                附件待发 24 小时，源文件变更后不会发送。
                {contact.nwt_uid &&
                  !contact.fingerprint &&
                  "内网通身份未经验证，请勿发送敏感内容。"}
              </p>
            )}
            {!waiting &&
              media.some((p) => p.kind === "image") &&
              !nativeRoom &&
              !contact.native_file_port &&
              !contact.clipboard && (
                <p className="hint">
                  这张图片将作为 PNG 文件发送，对方接收后即可查看。
                </p>
              )}
            {!waiting && confirm.length > 1 && (
              <p className="hint">
                {nativeRoom
                  ? "连续的文字和图片合成群图文，每条最多 16 张图片。文件和文件夹单独发送。"
                  : !contact.seat &&
                      contact.native_chat &&
                      contact.native_file_port &&
                      !contact.fingerprint
                    ? "连续的文字和图片合成单聊图文，每条最多 16 张图片，可一起撤回。文件和文件夹单独发送。"
                    : "按下列顺序提交，文件的接收时间由对方决定。"}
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
