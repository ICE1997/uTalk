import {
  useState,
  useEffect,
  useEffectEvent,
  type ClipboardEvent,
  type ReactNode,
} from "react";
import { listen } from "@tauri-apps/api/event";
import { invoke, isTauri } from "@tauri-apps/api/core";
import {
  FileText,
  Folder,
  FolderUp,
  Paperclip,
  Scissors,
  Send,
  X,
  Files,
} from "lucide-react";
import { Textarea } from "@/components/ui/textarea";
import { Button } from "@/components/ui/button";
import {
  Dialog,
  DialogContent,
  DialogHeader,
  DialogTitle,
  DialogDescription,
  DialogFooter,
} from "@/components/ui/dialog";
import { MemberPicker } from "./RoomActions";
import { target } from "./rooms";
import { Emoji } from "./Emoji";
import { formatSize } from "./Transfers";
import {
  useSession,
  displayName,
  canFiles,
  canFolders,
  peerInfo,
  type Contact,
} from "./session";

type Picked = {
  items?: number | null;
  token: string;
  name: string;
  size: number;
};
type Draft = Picked[] | { url: string; size: number };
const limit = 16 * 1024 * 1024;

async function png(file: File): Promise<Draft> {
  if (file.size > limit) throw Error("粘贴图片不能超过 16 MB");
  const img = await createImageBitmap(file);
  try {
    if (
      img.width > 16384 ||
      img.height > 16384 ||
      img.width * img.height > 32_000_000
    )
      throw Error("图片尺寸过大，请裁剪后重试");
    const c = document.createElement("canvas");
    c.width = img.width;
    c.height = img.height;
    const ctx = c.getContext("2d");
    if (!ctx) throw Error("无法处理剪贴板图片");
    ctx.drawImage(img, 0, 0);
    const blob = await new Promise<Blob>((resolve, reject) =>
      c.toBlob(
        (b) => (b ? resolve(b) : reject(Error("图片转换失败"))),
        "image/png",
      ),
    );
    if (blob.size > limit) throw Error("转换后的图片超过 16 MB，请裁剪后重试");
    const url = await new Promise<string>((resolve, reject) => {
      const reader = new FileReader();
      reader.onload = () => resolve(String(reader.result));
      reader.onerror = () => reject(Error("无法读取图片"));
      reader.readAsDataURL(blob);
    });
    return { url, size: blob.size };
  } finally {
    img.close();
  }
}

export function Composer({
  contact,
  insert,
  children,
  sendButton,
  jump,
}: {
  contact: Contact;
  insert: (value: string) => void;
  children: ReactNode;
  sendButton: ReactNode;
  jump: () => void;
}) {
  const textOnly = !canFiles(contact);
  const folders = canFolders(contact);
  const nativeRoom = !!contact.seat?.native;
  const [caption, setCaption] = useState("");
  const [pictures, setPictures] = useState<string[]>([]);
  const [draft, setDraft] = useState<Draft | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const [snipping, setSnipping] = useState(false);
  function close() {
    setDraft(null);
    setCaption("");
    setPictures([]);
    setError("");
  }
  async function prepare(action: () => Promise<Draft | null>) {
    if (busy) return;
    setBusy(true);
    setSnipping(false);
    try {
      setDraft(await action());
    } catch (e) {
      useSession.setState({ error: String(e) });
    } finally {
      setBusy(false);
    }
  }
  const [hover, setHover] = useState(false);
  function choose(dropToken?: string, folder = false) {
    return prepare(async () => {
      const picked = await invoke<Picked[]>("choose_files", {
        dropToken,
        folder,
      });
      if (picked.some((f) => f.items) && !folders)
        throw Error("当前会话不支持文件夹传输");
      if (picked.some((f) => !f.items) && textOnly)
        throw Error("当前联系人不支持单文件传输");
      return picked.length ? picked : null;
    });
  }
  type DragInfo = [[number, number] | null, string | null];
  const drag = useEffectEvent(([position, token]: DragInfo) => {
    const target =
      position &&
      document.elementFromPoint(
        position[0] / window.devicePixelRatio,
        position[1] / window.devicePixelRatio,
      );
    const inside =
      !!target?.closest(".conversation") &&
      !draft &&
      !busy &&
      !document.querySelector('[role="dialog"]');
    setHover(inside && !token);
    if (inside && token) void choose(token);
  });
  useEffect(() => {
    if ((textOnly && !folders) || !isTauri()) return;
    let alive = true;
    const stop = listen<DragInfo>("utalk-drag", ({ payload }) => {
      if (alive) drag(payload);
    });
    return () => {
      alive = false;
      void stop.then((fn) => fn()).catch(() => {});
    };
  }, [textOnly, folders]);
  function paste(e: ClipboardEvent) {
    const image = Array.from(e.clipboardData.files).find((f) =>
      f.type.startsWith("image/"),
    );
    if (!image || draft) return;
    e.preventDefault();
    if (textOnly) {
      useSession.setState({
        error: "当前连接仅支持文字，对方未提供文件传输端口。",
      });
      return;
    }
    void prepare(() => png(image));
  }
  async function screenshot() {
    try {
      await invoke("screen_clip");
      setSnipping(true);
      document.querySelector<HTMLTextAreaElement>("footer textarea")?.focus();
    } catch (e) {
      useSession.setState({ error: String(e) });
    }
  }
  async function send() {
    if (!draft || busy) return;
    const peer = peerInfo(contact);
    setBusy(true);
    setError("");
    try {
      if ("url" in draft)
        await invoke("send_image", {
          peer,
          data: draft.url.split(",")[1],
          caption: nativeRoom ? caption : undefined,
          room: target(contact.seat),
        });
      else {
        const failures = await invoke<{ token: string; reason: string }[]>(
          "send_files",
          {
            peer,
            room: target(contact.seat),
            caption: nativeRoom ? caption : undefined,
            pictures: nativeRoom ? pictures : undefined,
            tokens: draft.map((f) => f.token),
          },
        );
        if (failures.length) {
          const reasons = failures.map(
            (f) =>
              draft.find((p) => p.token === f.token)?.name + " · " + f.reason,
          );
          useSession.setState({
            error:
              "已提交 " +
              (draft.length - failures.length) +
              " 个，" +
              failures.length +
              " 个未提交。" +
              reasons.slice(0, 2).join("。"),
          });
        }
      }
      close();
      jump();
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
    }
  }
  const hasFolder = Array.isArray(draft) && draft.some((f) => f.items);
  return (
    <footer onPaste={paste}>
      {hover && (
        <div className="file-drop">
          <Files />
          <strong>松开以添加文件{folders && "或文件夹"}</strong>
          <span>发送给 {displayName(contact)} · 确认后发送</span>
        </div>
      )}
      {children}
      <div>
        <div className="file-tools">
          {contact.seat && <MemberPicker seat={contact.seat} insert={insert} />}
          <Emoji
            sticker={
              textOnly
                ? undefined
                : (url) =>
                    setDraft({ url, size: atob(url.split(",")[1]).length })
            }
            insert={insert}
            legacy={!contact.native_chat && contact.charset === "Gbk"}
          />
          {!textOnly && (
            <Button
              size="icon"
              variant="ghost"
              title="选择文件，可多选或拖入聊天窗口"
              aria-label="选择文件"
              disabled={busy}
              onClick={() => choose()}
            >
              <Paperclip />
            </Button>
          )}
          {folders && (
            <Button
              size="icon"
              variant="ghost"
              title="选择文件夹，也可以拖入聊天窗口"
              aria-label="选择文件夹"
              disabled={busy}
              onClick={() => choose(undefined, true)}
            >
              <FolderUp />
            </Button>
          )}
          {!textOnly && (
            <Button
              size="icon"
              variant="ghost"
              title="截图后按 Ctrl + V 粘贴"
              aria-label="截图"
              disabled={busy}
              onClick={screenshot}
            >
              <Scissors />
            </Button>
          )}
          <small className={snipping ? "clip-hint" : ""} aria-live="polite">
            {textOnly
              ? "原生文字 · Enter 发送 · Shift + Enter 换行"
              : snipping
                ? "截图后按 Ctrl + V 粘贴"
                : nativeRoom
                  ? "可拖入文件或文件夹 · Enter 发送"
                  : "Enter 发送 · Shift + Enter 换行"}
          </small>
        </div>
        {sendButton}
      </div>
      <Dialog
        open={!!draft}
        onOpenChange={(value) => {
          if (!value && !busy) close();
        }}
      >
        {draft && (
          <DialogContent className="batch-dialog">
            <DialogHeader>
              <DialogTitle>
                {"url" in draft
                  ? "发送图片"
                  : hasFolder
                    ? draft.length === 1
                      ? "发送文件夹"
                      : "发送附件"
                    : "发送文件"}
              </DialogTitle>
              <DialogDescription className="truncate">
                发送给 {displayName(contact)} ·{" "}
                {Array.isArray(draft)
                  ? (hasFolder && draft.length === 1
                      ? "文件夹 · "
                      : draft.length + (hasFolder ? " 项 · " : " 个文件 · ")) +
                    formatSize(draft.reduce((total, f) => total + f.size, 0))
                  : formatSize(draft.size)}
              </DialogDescription>
              {hasFolder && (
                <p className="hint">
                  将发送文件夹内的全部内容，包括隐藏文件和子目录。
                  {!contact.fingerprint && "内网通原生传输为明文。"}
                </p>
              )}
              {contact.seat && (
                <p className="hint">
                  {nativeRoom
                    ? "仅向当前在线且支持接收的群成员发送，离线成员不会补发。请保持在线直至传输完成。"
                    : "将逐一邀请当前在线的已加入成员接收，离线成员不会补发。"}
                </p>
              )}
              {"url" in draft &&
                !contact.native_file_port &&
                !contact.clipboard && (
                  <p className="text-sm text-muted-foreground">
                    这张图片将作为 PNG 文件发送，对方接收后即可查看。
                  </p>
                )}
            </DialogHeader>
            {"url" in draft ? (
              <img className="preview-draft" src={draft.url} alt="待发送图片" />
            ) : (
              <div className="draft-list">
                {draft.map((f) => (
                  <div className="file-top" key={f.token}>
                    <span
                      className="file-icon"
                      data-kind={f.items ? "folder" : undefined}
                    >
                      {f.items ? <Folder /> : <FileText />}
                    </span>
                    <div className="min-w-0 flex-1">
                      <strong className="block wrap-anywhere">{f.name}</strong>
                      <small className="text-muted-foreground">
                        {f.items ? `文件夹 · ${f.items} 项 · ` : ""}
                        {formatSize(f.size)}
                      </small>
                    </div>
                    {nativeRoom &&
                      !f.items &&
                      /\.(png|jpg|jpeg|gif|webp|bmp)$/i.test(f.name) && (
                        <label className="flex items-center gap-1 text-xs">
                          <input
                            type="checkbox"
                            checked={pictures.includes(f.token)}
                            disabled={busy}
                            onChange={(e) =>
                              setPictures(
                                e.target.checked
                                  ? [...pictures, f.token]
                                  : pictures.filter((id) => id !== f.token),
                              )
                            }
                          />
                          作为图片
                        </label>
                      )}
                    <Button
                      variant="ghost"
                      size="icon-sm"
                      aria-label={"移除 " + f.name}
                      disabled={busy}
                      onClick={() =>
                        draft.length === 1
                          ? close()
                          : setDraft(draft.filter((p) => p.token !== f.token))
                      }
                    >
                      <X />
                    </Button>
                  </div>
                ))}
              </div>
            )}
            {nativeRoom && (
              <Textarea
                aria-label="群附件说明"
                value={caption}
                onChange={(e) => setCaption(e.target.value)}
                placeholder="添加说明（可选），将先发送文字，再按顺序发送附件"
                maxLength={4096}
                disabled={busy}
                className="min-h-16 max-h-32"
              />
            )}
            {Array.isArray(draft) && draft.length > 1 && (
              <p className="hint">每项单独邀请对方接收，最多同时传输 3 个。</p>
            )}
            {error && (
              <p role="status" className="file-error">
                {error}
              </p>
            )}
            <DialogFooter>
              <Button variant="outline" disabled={busy} onClick={close}>
                取消
              </Button>
              <Button disabled={busy} onClick={send}>
                <Send />
                {busy ? "发送中…" : "确认发送"}
              </Button>
            </DialogFooter>
          </DialogContent>
        )}
      </Dialog>
    </footer>
  );
}
