import { useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { FileText, ImageIcon, RotateCcw } from "lucide-react";
import { Button } from "@/components/ui/button";
import { formatSize } from "./Transfers";
import type { McpDraft } from "./mcpDrafts";
import { useSecurity } from "./privacy";

function ImagePreview({ id, name }: { id: string; name: string }) {
  const [url, show] = useState("");
  const [error, report] = useState("");
  useEffect(() => {
    if (useSecurity.getState().locked !== false) return;
    let live = true;
    void invoke<string>("mcp_preview", { id })
      .then((data) => {
        if (!live || useSecurity.getState().locked !== false) return;
        // A review can only render an inline raster supplied by the desktop.
        if (!/^data:image\/(?:png|jpeg|webp);base64,/i.test(data))
          throw Error("不支持的预览格式");
        show(data);
      })
      .catch((e) => {
        if (live) report(String(e));
      });
    return () => {
      live = false;
    };
  }, [id]);
  if (error)
    return (
      <p role="alert" className="file-error">
        图片预览不可用。{error}
      </p>
    );
  if (!url) return <p role="status">正在加载图片预览…</p>;
  return (
    <img
      alt={"预览 " + name}
      src={url}
      onError={() => report("图片解码失败")}
    />
  );
}

export function DraftAttachment({
  draft,
  editable,
}: {
  draft: McpDraft;
  editable: boolean;
}) {
  const file = draft.attachment;
  if (!file) return null;
  const image = file.kind === "image";
  return (
    <div className="approval-attachment">
      <div className="approval-line">
        {image ? <ImageIcon size={18} /> : <FileText size={18} />}
        <strong>
          <bdi>{file.name}</bdi>
        </strong>
        <small>
          {image ? "图片" : "文件"} · {formatSize(file.size)}
        </small>
      </div>
      <p>
        <bdi>{file.path}</bdi>
      </p>
      {image && editable && <ImagePreview id={draft.id} name={file.name} />}
    </div>
  );
}

const deliveryStates: Record<string, string> = {
  pending: "待发送",
  queued: "已排队",
  waiting: "等待接收",
  transferring: "传输中",
  sent: "已发出",
  delivered: "已送达",
  failed: "失败",
  rejected: "已拒绝",
  cancelled: "已取消",
  offline: "离线",
  interrupted: "已中断",
  changed: "源文件已变化",
  expired: "已过期",
};

export function DraftDeliveries({
  draft,
  disabled,
  retry,
}: {
  draft: McpDraft;
  disabled: boolean;
  retry: (members: string[]) => void;
}) {
  const [selected, select] = useState<string[]>([]);
  const [confirmedIds, verify] = useState<string[]>([]);
  if (!draft.deliveries?.length) return null;
  // The desktop returns opaque IDs. Keep those out of display names while
  // distinguishing recipients with identical nicknames in both review steps.
  const totals = new Map<string, number>();
  const rows = draft.deliveries.map((row) => {
    const order = (totals.get(row.name) ?? 0) + 1;
    totals.set(row.name, order);
    return { ...row, order };
  });
  const name = (row: (typeof rows)[number]) =>
    totals.get(row.name)! > 1
      ? row.name + "（同名 " + row.order + "）"
      : row.name;
  const available = rows.filter((row) => row.retryable);
  const chosen = available.filter(({ id }) => selected.includes(id));
  const verifying =
    chosen.length > 0 &&
    chosen.length === confirmedIds.length &&
    chosen.every((row) => confirmedIds.includes(row.id));
  return (
    <div className="approval-deliveries">
      <div className="approval-line">
        <strong>成员发送状态 · {rows.length}</strong>
        {available.length > 0 && <small>可重试 {available.length} 人</small>}
      </div>
      <div className="approval-members">
        {rows.map((row) => (
          <label key={row.id}>
            {row.retryable && (
              <input
                type="checkbox"
                checked={selected.includes(row.id)}
                aria-label={"重试 " + name(row)}
                disabled={disabled || verifying}
                onChange={(e) => {
                  verify([]);
                  select(
                    e.target.checked
                      ? [...selected, row.id]
                      : selected.filter((id) => id !== row.id),
                  );
                }}
              />
            )}
            <bdi>{name(row)}</bdi>
            <small data-retryable={row.retryable}>
              {deliveryStates[row.status] ?? row.status}
            </small>
          </label>
        ))}
      </div>
      {rows.some((r) => r.status === "sent") && (
        <small>「已发出」表示消息已发送，尚未确认对方收到。</small>
      )}
      {available.length > 0 &&
        (verifying ? (
          <>
            <p className="approval-confirm">
              <span>
                仅向「<bdi>{draft.name}</bdi>」中以下 {chosen.length}{" "}
                人重发失败的内容。
                <bdi className="block font-medium">
                  {chosen.map(name).join("、")}
                </bdi>
              </span>
            </p>
            <div className="approval-actions">
              <Button
                key="retry-confirm"
                disabled={disabled}
                onClick={() => {
                  verify([]);
                  select([]);
                  retry(chosen.map((r) => r.id));
                }}
              >
                <RotateCcw />
                确认重试
              </Button>
              <Button
                variant="outline"
                disabled={disabled}
                onClick={() => verify([])}
              >
                取消重试
              </Button>
            </div>
          </>
        ) : (
          <div className="approval-actions">
            <Button
              variant="outline"
              key="retry-review"
              disabled={disabled || !chosen.length}
              onClick={() => verify(chosen.map((row) => row.id))}
            >
              <RotateCcw />
              核对重试 · {chosen.length} 人
            </Button>
          </div>
        ))}
    </div>
  );
}

export function ReviewHistory({ actions }: Pick<McpDraft, "actions">) {
  if (!actions?.length) return null;
  return (
    <details className="approval-history">
      <summary>审批记录 · {actions.length}</summary>
      <ol>
        {actions.map((entry, i) => (
          <li key={i}>
            <time>
              {new Date(entry.at).toLocaleString("zh-CN", { hour12: false })}
            </time>
            <span>{entry.action}</span>
          </li>
        ))}
      </ol>
    </details>
  );
}
