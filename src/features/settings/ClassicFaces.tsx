import { useEffect, useState } from "react";
import { Smile } from "lucide-react";
import { Button } from "@/components/ui/button";
import { importFaces, loadFaces, removeFaces, useFaces } from "@/stores/faces";

/** Faces are read from the local 内网通 install, never shipped with uTalk. */
export function ClassicFaces() {
  const count = useFaces((s) => s.faces.length);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  useEffect(() => void loadFaces(), []);
  async function run(task: () => Promise<unknown>) {
    setBusy(true);
    setError("");
    try {
      await task();
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
    }
  }
  return (
    <div className="preference">
      <Smile aria-hidden />
      <div>
        <label>内网通表情</label>
        {error && <p role="alert">{error}</p>}
      </div>
      <span className="flex items-center gap-1">
        {count > 0 && (
          <small className="mr-1 text-xs text-muted-foreground">
            {count} 个
          </small>
        )}
        {count > 0 && (
          <Button
            size="sm"
            variant="ghost"
            disabled={busy}
            onClick={() => void run(removeFaces)}
          >
            移除
          </Button>
        )}
        <Button
          size="sm"
          variant="outline"
          disabled={busy}
          aria-label="导入内网通表情"
          onClick={() => void run(importFaces)}
        >
          导入
        </Button>
      </span>
    </div>
  );
}
