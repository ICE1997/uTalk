import { transferApi } from "@/api/transfers";
import { useState } from "react";
import { RotateCcw } from "lucide-react";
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
import { useSession, canFiles, displayName } from "@/stores/session";
import { formatSize } from "@/lib/fileSize";

/** Re-invite the contact to an outgoing file that did not complete. */
export function RetryFile({
  item,
  thread,
}: {
  item: Transfer;
  thread: string;
}) {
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
