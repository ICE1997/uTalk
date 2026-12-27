import { useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { FileText, Folder, FolderUp, Paperclip, X } from "lucide-react";
import { Button } from "@/components/ui/button";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import type { Contact } from "@/types/session";
import { displayName, peerInfo, useSession } from "@/stores/session";
import { FileSize, type Attachment } from "./QueuedTexts";
import "@/outbox.css";

type Preview = Pick<Attachment, "size" | "items"> & {
  name: string;
  token: string;
};

// Offline tokens refer to a verified file snapshot, not an online draft.
// Keep this selection separate so sending it never consumes the text draft.
export function OfflineFiles({
  person,
  slots,
  disabled,
  jump,
}: {
  person: Contact;
  slots: number;
  disabled: boolean;
  jump: () => void;
}) {
  const [files, setFiles] = useState<Preview[]>([]);
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);
  const recipient = useRef(person);
  const active = useRef(false);
  const open = files.length > 0;

  function close() {
    if (active.current) return;
    setFiles([]);
    setError("");
  }
  async function run(task: () => Promise<void>) {
    if (active.current || disabled) return;
    active.current = true;
    setBusy(true);
    setError("");
    try {
      await task();
    } catch (e) {
      if (open) setError(String(e));
      else useSession.setState({ error: String(e) });
    } finally {
      active.current = false;
      setBusy(false);
    }
  }
  function pick(folder: boolean) {
    void run(async () => {
      if (slots <= files.length) throw Error("当前会话最多保留 32 项待发消息");
      if (!open) recipient.current = person;
      const added = await invoke<Preview[]>("pick_pending", { folder });
      if (!added.length) return;
      if (files.length + added.length > slots)
        throw Error("当前会话最多保留 32 项，请减少选择");
      setFiles([...files, ...added]);
    });
  }
  function confirm() {
    void run(async () => {
      const before = recipient.current;
      const { selected, peers } = useSession.getState();
      const current = peers[before.key];
      if (
        selected !== before.key ||
        !current ||
        current.changed ||
        current.addr !== before.addr ||
        current.node !== before.node ||
        current.fingerprint !== before.fingerprint ||
        current.nwt_uid !== before.nwt_uid
      )
        throw Error("联系人已变化，请重新选择附件");
      await invoke("enqueue_files", {
        key: before.key,
        peer: peerInfo(before),
        tokens: files.map((f) => f.token),
        schedule: { manual: false, ttl: 86400 },
      });
      setFiles([]);
      if (useSession.getState().selected === before.key) jump();
    });
  }
  return (
    <>
      <Button
        size="icon"
        variant="ghost"
        aria-label="选择文件"
        title="选择文件"
        disabled={busy || disabled}
        onClick={() => pick(false)}
      >
        <Paperclip />
      </Button>
      <Button
        size="icon"
        variant="ghost"
        aria-label="选择文件夹"
        title="选择文件夹"
        disabled={busy || disabled}
        onClick={() => pick(true)}
      >
        <FolderUp />
      </Button>
      <Dialog
        open={open}
        onOpenChange={(v) => {
          if (!v) close();
        }}
      >
        <DialogContent className="outbox-dialog">
          <DialogHeader>
            <DialogTitle className="truncate">
              发送给 {displayName(recipient.current)}
            </DialogTitle>
            <DialogDescription>
              附件待发 24 小时，文件变更后不会发送。
              {recipient.current.nwt_uid &&
                "内网通身份未经验证，请勿发送敏感内容。"}
            </DialogDescription>
          </DialogHeader>
          <ul className="queue-list" aria-label="待确认附件">
            {files.map((file) => (
              <li key={file.token} className="queue-row">
                <span className="queue-kind">
                  {file.items ? <Folder /> : <FileText />}
                </span>
                <div className="flex-1 min-w-0">
                  <div className="queue-name">{file.name}</div>
                  <small>
                    <FileSize file={file} />
                  </small>
                </div>
                <Button
                  size="icon"
                  variant="ghost"
                  aria-label={"移除 " + file.name}
                  disabled={busy}
                  onClick={() =>
                    setFiles(files.filter((f) => f.token !== file.token))
                  }
                >
                  <X />
                </Button>
              </li>
            ))}
          </ul>
          <div className="flex gap-2 flex-wrap">
            <Button
              size="sm"
              variant="outline"
              disabled={busy || disabled || files.length >= slots}
              onClick={() => pick(false)}
            >
              添加文件
            </Button>
            <Button
              size="sm"
              variant="outline"
              disabled={busy || disabled || files.length >= slots}
              onClick={() => pick(true)}
            >
              添加文件夹
            </Button>
          </div>
          {error && (
            <p role="alert" className="text-destructive">
              {error}
            </p>
          )}
          <DialogFooter>
            <Button variant="outline" disabled={busy} onClick={close}>
              取消
            </Button>
            <Button
              disabled={busy || disabled || files.length > slots}
              onClick={confirm}
            >
              确认发送
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>
    </>
  );
}
