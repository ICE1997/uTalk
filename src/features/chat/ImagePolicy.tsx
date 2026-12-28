import { transferApi } from "@/api/transfers";
import { useEffect, useState } from "react";
import { Select } from "@/components/ui/select";
import { Button } from "@/components/ui/button";
import {
  Dialog,
  DialogContent,
  DialogHeader,
  DialogTitle,
  DialogDescription,
  DialogFooter,
} from "@/components/ui/dialog";

export function ImagePolicy({
  thread,
  scope,
  close,
}: {
  thread: string;
  scope: string;
  close: () => void;
}) {
  const [value, setValue] = useState<number>();
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  useEffect(() => {
    let alive = true;
    transferApi
      .imagePolicy({ key: thread, scope })
      .then((n) => {
        if (alive) setValue(n);
      })
      .catch((e) => {
        if (alive) setError(String(e));
      });
    return () => {
      alive = false;
    };
  }, [thread, scope]);
  async function save() {
    setBusy(true);
    try {
      await transferApi.imagePolicy({ key: thread, scope, mib: value });
      close();
    } catch (e) {
      setError(String(e));
      setBusy(false);
    }
  }
  return (
    <Dialog
      open
      onOpenChange={(v) => {
        if (!v) close();
      }}
    >
      <DialogContent>
        <DialogHeader>
          <DialogTitle>图片自动接收</DialogTitle>
          <DialogDescription>
            仅对当前
            {scope.startsWith("nwt:") ? "群" : "联系人的这台设备"}生效。
          </DialogDescription>
        </DialogHeader>
        <label className="flex items-center justify-between gap-2 text-sm">
          单张图片上限
          <Select
            aria-label="单张图片上限"
            value={value ?? 0}
            disabled={busy || value === undefined}
            onChange={(e) => setValue(Number(e.target.value))}
          >
            <option value={0}>关闭，手动接收</option>
            {[1, 2, 4, 8, 16].map((n) => (
              <option key={n} value={n}>
                {n} MiB
              </option>
            ))}
          </Select>
        </label>
        <p className="hint">
          超过上限的图片需要对方重发。文件和文件夹仍需手动接收。
        </p>
        {error && <p role="alert">{error}</p>}
        <DialogFooter>
          <Button variant="outline" onClick={close}>
            取消
          </Button>
          <Button disabled={busy || value === undefined} onClick={save}>
            保存设置
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}
