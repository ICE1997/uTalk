import { useState } from "react";
import { FolderOpen, X } from "lucide-react";
import { Button } from "@/components/ui/button";
import { mcpApi } from "@/api/mcp";

export function GrantRoots({
  visible,
  roots,
  setRoots,
  editingDisabled,
  setPicking,
}: {
  visible: boolean;
  roots: string[];
  setRoots: (roots: string[]) => void;
  editingDisabled: boolean;
  setPicking: (picking: boolean) => void;
}) {
  const [rootError, report] = useState("");

  if (!visible) return null;
  async function addRoot() {
    if (editingDisabled || roots.length >= 8) return;
    setPicking(true);
    report("");
    try {
      const path = await mcpApi.pickRoot();
      if (!path) return;
      if (roots.some((p) => p.toLowerCase() === path.toLowerCase())) {
        report("该目录已添加。");
        return;
      }
      setRoots([...roots, path]);
    } catch (e) {
      report(String(e));
    } finally {
      setPicking(false);
    }
  }

  return (
    <div className="mcp-roots">
      <div className="mcp-row">
        <strong>授权目录 · {roots.length}/8</strong>
        <Button
          type="button"
          size="sm"
          variant="outline"
          disabled={editingDisabled || roots.length >= 8}
          onClick={() => void addRoot()}
        >
          <FolderOpen />
          添加目录
        </Button>
      </div>
      <p className="mcp-caption">
        客户端可查看目录名并直接发送其中的图片和文件。请选择本地磁盘或移动盘上的子目录，避开含敏感资料的目录。
      </p>
      {roots.map((path) => (
        <div className="mcp-root" key={path}>
          <bdi>{path}</bdi>
          <Button
            type="button"
            variant="ghost"
            size="icon-sm"
            aria-label={"移除目录 " + path}
            disabled={editingDisabled}
            onClick={() => {
              setRoots(roots.filter((item) => item !== path));
              report("");
            }}
          >
            <X />
          </Button>
        </div>
      ))}
      {rootError && (
        <p role="alert" className="file-error">
          {rootError}
        </p>
      )}
    </div>
  );
}
