import { useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { ArrowUpToLine, Gauge } from "lucide-react";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import {
  Dialog,
  DialogContent,
  DialogTitle,
  DialogDescription,
  DialogFooter,
  DialogHeader,
} from "@/components/ui/dialog";
import { useDialogFocus } from "@/hooks/useDialogFocus";
import type { Transfer } from "@/types/session";

export function TaskControls({ item }: { item: Transfer }) {
  const focus = useDialogFocus();
  const [visible, open] = useState(false);
  const [value, change] = useState("");
  const [busy, lock] = useState(false);
  const [error, report] = useState("");
  if (item.stage !== "queued" && item.stage !== "transferring") return null;
  async function tune(first: boolean) {
    if (busy) return;
    lock(true);
    report("");
    try {
      await invoke("tune_transfer", {
        uid: item.uid,
        first,
        rate: first ? null : Number(value),
      });
      open(false);
    } catch (e) {
      report(String(e));
    } finally {
      lock(false);
    }
  }
  const valid =
    /^\d+$/.test(value) &&
    (Number(value) === 0 || (Number(value) >= 64 && Number(value) <= 1048576));
  return (
    <>
      {item.stage === "queued" && (
        <Button
          size="sm"
          variant="ghost"
          disabled={busy}
          title="优先安排此任务，不中断正在进行的传输"
          onClick={() => void tune(true)}
        >
          <ArrowUpToLine />
          优先传输
        </Button>
      )}
      <Button
        size="sm"
        variant="ghost"
        title="设置单项限速"
        onClick={() => {
          focus.release();
          change(String(item.rate_kib ?? 0));
          report("");
          open(true);
        }}
      >
        <Gauge />
        {item.rate_kib ? item.rate_kib + " KiB/s" : "单项限速"}
      </Button>
      {error && !visible && <span className="file-error">{error}</span>}
      <Dialog open={visible} onOpenChange={open}>
        <DialogContent finalFocus={focus.opener}>
          <DialogHeader>
            <DialogTitle>单项限速</DialogTitle>
            <DialogDescription className="break-all">
              {item.file.name} · 仅对本次传输生效，同时受全局限速约束。
            </DialogDescription>
          </DialogHeader>
          <label className="space-y-2 text-sm">
            速度上限（KiB/s）
            <Input
              autoFocus
              inputMode="numeric"
              value={value}
              onChange={(e) => change(e.target.value)}
            />
          </label>
          <p className="hint">输入 64 至 1048576，填 0 取消单项限速。</p>
          {error && (
            <p role="alert" className="file-error">
              {error}
            </p>
          )}
          <DialogFooter>
            <Button variant="outline" onClick={() => open(false)}>
              取消
            </Button>
            <Button disabled={busy || !valid} onClick={() => void tune(false)}>
              应用限速
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>
    </>
  );
}
