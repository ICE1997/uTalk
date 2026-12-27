import { transferApi } from "@/api/transfers";
import type { Limits } from "@/types/transfers";
import { Select } from "@/components/ui/select";
import { useEffect, useState } from "react";
import { Gauge } from "lucide-react";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import {
  Dialog,
  DialogContent,
  DialogHeader,
  DialogDescription,
  DialogTitle,
  DialogFooter,
} from "@/components/ui/dialog";

export { BATCH_LIMIT, selectable } from "./batchTargets";
export { TransferBatch } from "./TransferBatch";

const defaults: Limits = { parallel: 3, uploadKib: 0, downloadKib: 0 };

function LimitsForm({ close }: { close: () => void }) {
  const [values, set] = useState<Limits | null>(null);
  const [busy, lock] = useState(false);
  const [error, report] = useState("");
  useEffect(() => {
    let live = true;
    void transferApi
      .limits()
      .then((l) => {
        if (live) set(l);
      })
      .catch((e) => {
        if (live) report(String(e));
      });
    return () => {
      live = false;
    };
  }, []);
  return (
    <form
      className="space-y-4"
      onSubmit={async (e) => {
        e.preventDefault();
        if (!values || busy) return;
        if (
          ![values.uploadKib, values.downloadKib].every(
            (v) =>
              Number.isInteger(v) && (v === 0 || (v >= 64 && v <= 1048576)),
          )
        )
          return report("限速请输入 0 或 64 至 1048576 的整数");
        lock(true);
        report("");
        try {
          await transferApi.setLimits({ limits: values });
          close();
        } catch (e) {
          report(String(e));
        } finally {
          lock(false);
        }
      }}
    >
      <DialogHeader>
        <DialogTitle>传输设置</DialogTitle>
        <DialogDescription>
          同方向的文件和文件夹共用限速。输入 0 表示不限速。
        </DialogDescription>
      </DialogHeader>
      {values && (
        <fieldset disabled={busy} className="grid gap-3 text-sm">
          <label className="flex items-center justify-between">
            最大并发任务
            <Select
              value={values.parallel}
              onChange={(e) =>
                set({ ...values, parallel: Number(e.target.value) })
              }
            >
              {[2, 3, 4, 5, 6, 7, 8].map((n) => (
                <option key={n} value={n}>
                  {n} 个
                </option>
              ))}
            </Select>
          </label>
          {(["uploadKib", "downloadKib"] as const).map((key) => (
            <label key={key} className="flex items-center justify-between">
              {key === "uploadKib" ? "上传" : "下载"}限速 (KiB/s)
              <Input
                className="w-32"
                type="number"
                required
                min={0}
                max={1048576}
                value={Number.isNaN(values[key]) ? "" : values[key]}
                onChange={(e) =>
                  set({ ...values, [key]: e.target.valueAsNumber })
                }
              />
            </label>
          ))}
          <p className="text-xs text-muted-foreground">
            限速保存后立即生效。调低并发数不会中断正在传输的任务。
          </p>
        </fieldset>
      )}
      {error && (
        <p className="file-error" role="alert">
          {error}
        </p>
      )}
      <DialogFooter>
        <Button
          type="button"
          variant="ghost"
          disabled={busy}
          onClick={() => set(defaults)}
        >
          恢复默认
        </Button>
        <Button type="button" variant="outline" disabled={busy} onClick={close}>
          取消
        </Button>
        <Button type="submit" disabled={!values || busy}>
          保存传输设置
        </Button>
      </DialogFooter>
    </form>
  );
}

export function TransferTools() {
  const [open, setOpen] = useState(false);
  return (
    <>
      <Button
        size="icon-sm"
        variant="ghost"
        title="传输设置"
        aria-label="传输设置"
        onClick={() => setOpen(true)}
      >
        <Gauge />
      </Button>
      <Dialog open={open} onOpenChange={setOpen}>
        <DialogContent className="grid-cols-[minmax(0,1fr)] max-h-[94dvh] overflow-auto">
          <LimitsForm close={() => setOpen(false)} />
        </DialogContent>
      </Dialog>
    </>
  );
}
