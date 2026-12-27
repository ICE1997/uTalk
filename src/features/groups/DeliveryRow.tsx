import { transferApi } from "@/api/transfers";
import { Button } from "@/components/ui/button";
import { useSession } from "@/stores/session";
import {
  formatSize,
  metrics,
  reused,
  estimate,
} from "@/features/transfers/Transfers";
import { TaskControls } from "@/features/transfers/TaskControls";
import type { Delivery } from "@/types/rooms";
import type { Transfer } from "@/types/session";

const labels: Record<string, string> = {
  sent: "已发送",
  offline: "离线",
  queued: "准备中",
  changed: "源已变化，请重选",
  interrupted: "已中断",
  pending: "待确认",
  delivered: "已送达",
  failed: "未确认",
  cancelled: "已取消",
  rejected: "已拒收",
};

function deliveryStatus({ uid, status }: Delivery, current?: Transfer) {
  if (!uid) return labels[status] ?? status;
  if (status === "failed") return "待重试";
  if (status === "delivered") return "已发送";
  if (status !== "pending") return labels[status] ?? status;
  if (current?.stage === "queued") return "排队中";
  if (current?.stage !== "transferring") return "等待接收";
  if (current.paused) return "已暂停";
  const percent = Math.floor(
    (current.done * 100) / Math.max(1, current.file.size),
  );
  return Math.min(99, percent) + "%";
}

function transferSummary({ summary, status }: Delivery) {
  if (!summary?.elapsed_ms) return;
  let detail = metrics(summary);
  if (summary.resumed > 0) {
    const amount =
      status === "delivered"
        ? reused(summary.resumed, summary.done)
        : formatSize(summary.resumed);
    detail += " · 沿用 " + amount;
  } else if (status === "delivered") {
    detail += summary.repeated ? " · 从头重传，沿用 0 B" : " · 完整传输";
  }
  return detail;
}

type Props = {
  delivery: Delivery;
  transfer?: Transfer | null;
  retryable: boolean;
  allowDirect: boolean;
  switching: boolean;
  onDirect: (uid: string) => void;
  onRetry: (uid: string) => void;
  setError: (error: string) => void;
};

export function DeliveryRow({
  delivery: d,
  transfer,
  retryable,
  allowDirect,
  switching,
  onDirect,
  onRetry,
  setError,
}: Props) {
  const recipientUid = d.uid;
  const share = transfer?.group_share;
  // 进度只影响当前成员，已完成的任务不再订阅旧进度。
  const current = useSession((s) =>
    recipientUid && d.status === "pending"
      ? s.progressByMember[recipientUid]
      : undefined,
  );
  const transferring = current?.stage === "transferring";
  const showError = (error: unknown) => setError(String(error));
  return (
    <div className="room-row flex-wrap">
      <span className="mini-face">{d.member.nick[0]}</span>
      <span className="min-w-32 flex-1">
        <span className="block truncate">
          {d.member.nick}
          {d.individual && " · 单聊接收"}
        </span>
        {transferring && (
          <progress
            className="block mt-1 h-1.5 w-full accent-primary"
            aria-label={d.member.nick + " 的传输进度"}
            value={current.done}
            max={Math.max(1, current.file.size)}
          />
        )}
        {transferring && !current.paused && (
          <small className="block text-muted-foreground">
            {estimate(current.file.size - current.done, current.bps ?? 0)}
          </small>
        )}
        {d.summary?.reason && (
          <small className="block text-destructive">{d.summary.reason}</small>
        )}
        {d.status === "failed" && share?.durable && !d.summary?.reason && (
          <small className="block text-muted-foreground">
            上次发送结果未知，请先核对
          </small>
        )}

        {!!d.summary?.elapsed_ms && !transfer?.file.image && (
          <small className="block text-muted-foreground">
            {transferSummary(d)}
          </small>
        )}
      </span>
      <span>{deliveryStatus(d, current)}</span>
      <div className="ml-auto flex flex-wrap items-center gap-1 empty:hidden">
        {current && <TaskControls item={current} />}
        {recipientUid && allowDirect && (
          <Button
            size="sm"
            variant="outline"
            onClick={() => onDirect(recipientUid)}
          >
            单聊补发
          </Button>
        )}
        {recipientUid && share && (retryable || d.status === "delivered") && (
          <Button
            size="sm"
            variant="outline"
            disabled={switching}
            onClick={() => onRetry(recipientUid)}
          >
            {d.status === "delivered" ? "再发一次" : "重试"}
          </Button>
        )}
        {recipientUid && transfer && share?.durable && retryable && (
          <Button
            size="sm"
            variant="outline"
            disabled={switching}
            onClick={() => {
              setError("");
              transferApi
                .cancelGroupJob({ uid: transfer.uid, recipient: recipientUid })
                .catch(showError);
            }}
          >
            取消补发
          </Button>
        )}
        {recipientUid && transferring && (
          <Button
            size="sm"
            variant="outline"
            onClick={() =>
              transferApi
                .pause({ uid: recipientUid, paused: !current.paused })
                .catch(showError)
            }
          >
            {current.paused ? "继续" : "暂停"}
          </Button>
        )}
        {recipientUid && d.status === "pending" && (
          <Button
            size="sm"
            variant="outline"
            onClick={() =>
              transferApi.cancel({ uid: recipientUid }).catch(showError)
            }
          >
            取消
          </Button>
        )}
      </div>
    </div>
  );
}
