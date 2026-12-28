import { useState } from "react";
import { Download } from "lucide-react";
import { Button } from "@/components/ui/button";
import { Select } from "@/components/ui/select";
import { useSession } from "@/stores/session";
import type { Transfer } from "@/types/session";
import type { useFileCommand } from "./useFileCommand";

/** Accept or decline an incoming file, choosing how name clashes resolve. */
export function AcceptFile({
  item,
  busy,
  run,
}: {
  item: Transfer;
  busy: boolean;
  run: ReturnType<typeof useFileCommand>["run"];
}) {
  const directory = useSession((s) => s.directory);
  const [collision, setCollision] = useState("rename");
  return (
    <div className="file-actions">
      <span title={directory} className="truncate">
        {collision === "replace"
          ? "将在保存窗口中选择目标并确认覆盖"
          : "保存到 " + directory}
      </span>
      <Select
        disabled={busy}
        aria-label="同名处理"
        value={collision}
        onChange={(e) => setCollision(e.target.value)}
      >
        <option value="rename">同名自动改名</option>
        <option value="skip">同名跳过</option>
        {!item.folder && <option value="replace">确认后覆盖</option>}
      </Select>
      <Button
        variant="ghost"
        disabled={busy}
        size="sm"
        onClick={() => run("cancel_file")}
      >
        拒绝
      </Button>
      {collision !== "replace" && (
        <Button
          variant="outline"
          size="sm"
          disabled={busy}
          onClick={() => run("accept_file", { saveAs: true, collision })}
        >
          {item.folder ? "选目录" : "另存为"}
        </Button>
      )}
      <Button
        size="sm"
        disabled={busy}
        onClick={() => run("accept_file", { collision })}
      >
        <Download />
        {collision === "replace" ? "选择文件…" : "接收"}
      </Button>
    </div>
  );
}
