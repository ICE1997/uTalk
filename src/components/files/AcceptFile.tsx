import { Download } from "lucide-react";
import { Button } from "@/components/ui/button";
import { useSession } from "@/stores/session";
import type { Transfer } from "@/types/session";
import type { useFileCommand } from "./useFileCommand";

/** Accept or decline an incoming file. A name clash gets a new name; the
 *  save dialog of 另存为 is where a file is replaced. */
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
  return (
    <div className="file-actions">
      <Button
        variant="ghost"
        disabled={busy}
        size="sm"
        onClick={() => run("cancel_file")}
      >
        拒绝
      </Button>
      <Button
        variant="ghost"
        size="sm"
        disabled={busy}
        onClick={() =>
          run(
            "accept_file",
            // The save dialog asks before it replaces an existing file.
            item.folder ? { saveAs: true } : { collision: "replace" },
          )
        }
      >
        {item.folder ? "选目录" : "另存为"}
      </Button>
      <Button
        size="sm"
        disabled={busy}
        title={"保存到 " + directory}
        onClick={() => run("accept_file", {})}
      >
        <Download />
        接收
      </Button>
    </div>
  );
}
