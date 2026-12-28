import { useState } from "react";
import { History, Clock3 } from "lucide-react";
import { Button } from "@/components/ui/button";
import type { Item } from "@/types/outbox";
import type { Contact } from "@/types/session";
import { useSession } from "@/stores/session";
import { latestIssue } from "@/lib/recovery";

export function ContactHint({
  person,
  open,
  queue,
  items,
}: {
  person: Contact;
  open: () => void;
  queue: () => void;
  items: Item[];
}) {
  const attention = items.filter((i) =>
    ["manual", "changed", "failed", "unknown"].includes(i.state),
  );
  const issue = attention.find((i) => i.state !== "manual");
  if (attention.length)
    return (
      <div className="move-hint">
        <Clock3 size={16} />
        <span className="truncate">
          {issue?.state === "changed"
            ? issue.reply != null
              ? "待发引用或附件已失效"
              : "待发附件已变更或无法读取"
            : issue
              ? "有待发任务需要核对"
              : attention.length + " 项待手动发送"}
        </span>
        <Button size="sm" variant="outline" onClick={queue}>
          查看待发送
        </Button>
      </div>
    );
  return <RecoveryHint person={person} open={open} pending={items} />;
}

export function RecoveryHint({
  person,
  open,
  pending = [],
}: {
  pending?: Item[];
  person: Contact;
  open: () => void;
}) {
  const issue = useSession((s) => latestIssue(s.transfers, person));
  const [hidden, hide] = useState("");
  if (!issue || issue.item.uid === hidden) return null;
  const t = issue.item;
  if (
    t.outgoing &&
    pending.some(
      (i) =>
        i.file &&
        i.file.attempts > 0 &&
        ["waiting", "sending"].includes(i.state) &&
        i.body === t.file.name,
    )
  )
    return null;
  return (
    <div className="move-hint">
      <History size={16} />
      <span className="truncate" title={t.file.name}>
        {t.file.name} 曾中断 ·{" "}
        {t.outgoing
          ? t.folder
            ? "请重新选择原文件夹"
            : "可确认后重发邀请"
          : "请对方重发邀请，接收时选择原目录"}
      </span>
      <Button size="sm" variant="outline" onClick={open}>
        查看中断记录
      </Button>
      <Button size="sm" variant="ghost" onClick={() => hide(t.uid)}>
        知道了
      </Button>
    </div>
  );
}
