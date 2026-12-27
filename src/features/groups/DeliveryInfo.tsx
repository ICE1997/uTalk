import { transferApi } from "@/api/transfers";
import { useState } from "react";
import { MessageRetries } from "./RoomTextTasks";
import { CircleCheck } from "lucide-react";
import { Button } from "@/components/ui/button";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogHeader,
  DialogTitle,
  DialogFooter,
} from "@/components/ui/dialog";
import type { Message } from "@/types/session";
import { useDeliveryNodes } from "./roomContacts";
import { useDialogFocus } from "@/hooks/useDialogFocus";
import { DeliveryRow } from "./DeliveryRow";
import type { Delivery } from "@/types/rooms";

export function DeliveryInfo({
  m,
  thread,
}: {
  m: Pick<Message, "transfer" | "details"> & { id?: number };
  thread?: string;
}) {
  const [open, setOpen] = useState(false);
  const [error, setError] = useState("");
  const list = m.details!.deliveries;
  const focus = useDialogFocus();
  const share = m.transfer?.group_share;
  // 即使 uTalk 成员离线，也不能切换到经典版单聊补发。
  const nodes = useDeliveryNodes(open && !!share);
  const until = share?.auto_until ?? 0;
  const [outcome, setOutcome] = useState("");
  const retryable = (status: string) =>
    status === "failed" ||
    (!!share?.durable && ["interrupted", "offline"].includes(status));
  const count = list.filter((d) => d.uid && retryable(d.status)).length;
  const [selected, select] = useState<string>();
  const [switching, setSwitching] = useState(false);
  const allowDirect = (d: Delivery) =>
    !!(
      share &&
      (!m.transfer?.folder || share.durable) &&
      !d.individual &&
      !nodes?.has(d.member.id) &&
      ["failed", "interrupted"].includes(d.status) &&
      (share.durable || d.summary?.done)
    );
  const retry = selected
    ? list.find((d) => d.uid === selected && allowDirect(d))
    : undefined;
  async function batch() {
    if (!m.transfer || switching) return;
    setSwitching(true);
    setOutcome("");
    setError("");
    try {
      const n = await transferApi.retryGroupBatch({
        uid: m.transfer.uid,
      });
      setOutcome(`已重新邀请 ${n} 人`);
    } catch (e) {
      setError(String(e));
    } finally {
      setSwitching(false);
    }
  }
  async function resend(recipient: string, toDirect?: boolean) {
    if (!m.transfer || switching) return;
    setSwitching(true);
    setError("");
    if (!toDirect) setOutcome("");
    try {
      await transferApi.retryGroupFile({
        uid: m.transfer.uid,
        recipient,
        ...(toDirect ? { toDirect } : {}),
      });
      if (toDirect) select(undefined);
    } catch (e) {
      setError(String(e));
    } finally {
      setSwitching(false);
    }
  }
  const sent = list.filter(
    (d) => d.status === "delivered" || d.status === "sent",
  ).length;
  const native =
    thread?.startsWith("room:nwt:") || list.some((d) => d.status === "sent");
  const action = m.transfer || native ? "已发送" : "已送达";
  return (
    <>
      <button
        className="delivery-button"
        onClick={() => {
          focus.release();
          select(undefined);
          setError("");
          setOutcome("");
          setOpen(true);
        }}
        title={native ? "查看成员发送情况" : "查看成员送达情况"}
      >
        <CircleCheck />
        {action} {sent}/{list.length}
      </button>
      <Dialog open={open} onOpenChange={setOpen}>
        <DialogContent
          finalFocus={focus.opener}
          className="max-h-[92dvh] overflow-y-auto sm:max-w-xl"
        >
          <DialogHeader>
            <DialogTitle>
              {native ? "成员发送情况" : "成员送达情况"}
            </DialogTitle>
            <DialogDescription>
              {action} {sent} / {list.length} ·{" "}
              {native ? "原生群文字无送达回执，" : ""}
              {!m.transfer
                ? "只可向原消息中离线或未确认的成员补发。"
                : until * 1000 > Date.now()
                  ? "离线或断线成员上线时自动补发，有效至 " +
                    new Date(until * 1000).toLocaleString() +
                    "。"
                  : until
                    ? "自动补发已过期。"
                    : "离线成员不会自动补发。"}
              {list.some((d) => d.individual) &&
                " 单聊接收的文件中断后，可重试对应成员，请对方选择「续传」。"}
              {m.transfer?.group_share &&
                (!m.transfer.folder || share?.durable) &&
                list.some((d) => !d.individual && retryable(d.status)) &&
                " 经典版点群卡片「接收」可能从头下载。"}
            </DialogDescription>
          </DialogHeader>
          {open &&
            !m.transfer &&
            thread &&
            m.id != null &&
            list.some(
              (d) => d.status === "offline" || d.status === "failed",
            ) && <MessageRetries thread={thread} id={m.id} />}
          {!retry && share?.durable && count > 0 && (
            <Button variant="outline" disabled={switching} onClick={batch}>
              批量重试未完成成员（{count}）
            </Button>
          )}
          {outcome && (
            <p role="status" className="hint">
              {outcome}
            </p>
          )}
          {retry ? (
            <>
              <p className="text-sm wrap-anywhere">
                仅向「{retry.member.nick}」单聊补发「{m.transfer?.file.name}
                」。原群卡片的残片无法沿用，首次补发可能从头下载。之后可在这里重试，单聊邀请无法撤回。
              </p>
              <DialogFooter>
                <Button
                  variant="outline"
                  disabled={switching}
                  onClick={() => select(undefined)}
                >
                  返回
                </Button>
                <Button
                  disabled={switching}
                  onClick={() => retry.uid && resend(retry.uid, true)}
                >
                  确认单聊补发
                </Button>
              </DialogFooter>
            </>
          ) : (
            <div className="room-list">
              {list.map((delivery) => (
                <DeliveryRow
                  key={delivery.member.id}
                  delivery={delivery}
                  transfer={m.transfer}
                  retryable={retryable(delivery.status)}
                  allowDirect={allowDirect(delivery)}
                  switching={switching}
                  onDirect={(uid) => {
                    setError("");
                    select(uid);
                  }}
                  onRetry={(uid) => resend(uid)}
                  setError={setError}
                />
              ))}
            </div>
          )}
          {error && <p className="file-error">{error}</p>}
        </DialogContent>
      </Dialog>
    </>
  );
}
