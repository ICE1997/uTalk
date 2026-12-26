import { useState, type ClipboardEvent, type ReactNode } from "react";
import { invoke } from "@tauri-apps/api/core";
import { FileText, Paperclip, Scissors, Send } from "lucide-react";
import { Button } from "@/components/ui/button";
import {
  Dialog,
  DialogContent,
  DialogHeader,
  DialogTitle,
  DialogDescription,
  DialogFooter,
} from "@/components/ui/dialog";
import { formatSize } from "./Transfers";
import { useSession, displayName, type Contact } from "./session";

type Picked = { token: string; name: string; size: number };
type Draft = Picked | { url: string; size: number };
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
  children,
  sendButton,
  jump,
}: {
  contact: Contact;
  children: ReactNode;
  sendButton: ReactNode;
  jump: () => void;
}) {
  const [draft, setDraft] = useState<Draft | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const [snipping, setSnipping] = useState(false);
  function close() {
    setDraft(null);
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
  function paste(e: ClipboardEvent) {
    const image = Array.from(e.clipboardData.files).find((f) =>
      f.type.startsWith("image/"),
    );
    if (!image || draft) return;
    e.preventDefault();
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
    const { addr, user, host } = contact;
    setBusy(true);
    setError("");
    try {
      if ("url" in draft)
        await invoke("send_image", {
          addr,
          user,
          host,
          data: draft.url.split(",")[1],
        });
      else await invoke("send_file", { addr, user, host, token: draft.token });
      close();
      jump();
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
    }
  }
  return (
    <footer onPaste={paste}>
      {children}
      <div>
        <div className="file-tools">
          <Button
            size="icon"
            variant="ghost"
            title="选择文件"
            aria-label="选择文件"
            disabled={busy}
            onClick={() => prepare(() => invoke<Picked | null>("choose_file"))}
          >
            <Paperclip />
          </Button>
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
          <small className={snipping ? "clip-hint" : ""} aria-live="polite">
            {snipping
              ? "截图后按 Ctrl + V 粘贴"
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
          <DialogContent>
            <DialogHeader>
              <DialogTitle>
                {"url" in draft ? "发送图片" : "发送文件"}
              </DialogTitle>
              <DialogDescription className="truncate">
                发送给 {displayName(contact)} · {formatSize(draft.size)}
              </DialogDescription>
              {"url" in draft && !contact.clipboard && (
                <p className="text-sm text-muted-foreground">
                  这张图片将作为 PNG 文件发送，对方接收后即可查看。
                </p>
              )}
            </DialogHeader>
            {"url" in draft ? (
              <img className="preview-draft" src={draft.url} alt="待发送图片" />
            ) : (
              <div className="file-top">
                <span className="file-icon">
                  <FileText />
                </span>
                <strong className="wrap-anywhere">{draft.name}</strong>
              </div>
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
