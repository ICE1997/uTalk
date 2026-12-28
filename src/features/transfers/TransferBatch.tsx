import { useDialogFocus } from "@/hooks/useDialogFocus";
import { useState } from "react";
import type { Filter } from "@/types/transfers";
import { Button } from "@/components/ui/button";
import {
  Dialog,
  DialogContent,
  DialogHeader,
  DialogDescription,
  DialogTitle,
  DialogFooter,
} from "@/components/ui/dialog";
import type { TransferRecord } from "@/types/session";
import { useSession, displayName } from "@/stores/session";
import { formatSize } from "@/lib/fileSize";
import {
  BATCH_LIMIT,
  batchTargets,
  type Operation,
  type Target,
} from "./batchTargets";
import { runBatch, type BatchPlan } from "./batchActions";

const actions = {
  accept: "接收",
  reject: "拒绝",
  pause: "暂停",
  continue: "继续",
  retry: "重试",
  recover: "恢复中断任务",
  cancelWaiting: "取消等待",
  cancel: "取消任务",
} satisfies Record<Operation, string>;

function confirmation({ op, directory, targets }: BatchPlan) {
  switch (op) {
    case "accept":
      return `接收至 ${directory}。同名项目自动编号，断点校验通过后继续接收。`;
    case "reject":
      return "拒绝以下接收邀请。";
    case "cancel":
      return "停止以下任务，不保存新断点。";
    case "cancelWaiting":
      return "停止等待以下成员上线，不影响其他成员。";
    default:
      return [
        targets.some((t) => t.item.outgoing) && "重新邀请所列联系人。",
        targets.some((t) => !t.item.outgoing) &&
          `群附件接收至 ${directory}。同名项目自动编号，没有匹配断点时从头接收。`,
      ]
        .filter(Boolean)
        .join("");
  }
}

export function TransferBatch({
  scope,
  available,
  picked,
  choose,
}: {
  scope: Filter["status"];
  available: TransferRecord[];
  picked: string[];
  choose: (v: string[]) => void;
}) {
  const peers = useSession((s) => s.peers);
  const directory = useSession((s) => s.directory);
  const [busy, lock] = useState(false);
  const [note, report] = useState("");
  const focus = useDialogFocus();
  const [plan, review] = useState<BatchPlan | null>(null);
  const progress = useSession((s) => s.progressByMember);
  const selectedIds = new Set(picked);
  const selected = available.filter((record) =>
    selectedIds.has(record.item.uid),
  );
  const all = selected.length === Math.min(BATCH_LIMIT, available.length);

  async function run(
    op: Operation,
    targets: Target[],
    confirmedDir = directory,
  ) {
    if (busy) return;
    lock(true);
    report("");
    try {
      report(await runBatch({ op, targets, directory: confirmedDir }, scope));
      choose([]);
      review(null);
    } finally {
      lock(false);
    }
  }
  function start(op: Operation, targets: Target[]) {
    if (op === "pause" || op === "continue") void run(op, targets);
    else {
      focus.release();
      review({ op, targets, directory });
    }
  }
  return (
    <>
      {selected.length > 0 ? (
        <div className="bulk-tools" role="group" aria-label="批量操作">
          <label
            className="flex gap-1.5 items-center text-xs"
            title={`全选已加载的可操作任务，最多 ${BATCH_LIMIT} 项`}
          >
            <input
              type="checkbox"
              disabled={busy}
              checked={all}
              ref={(node) => {
                if (node) node.indeterminate = !all;
              }}
              onChange={(e) =>
                choose(
                  e.target.checked
                    ? available.slice(0, BATCH_LIMIT).map((r) => r.item.uid)
                    : [],
                )
              }
            />
            全选（{selected.length}）
          </label>
          {(Object.keys(actions) as Operation[]).map((op) => {
            const targets = batchTargets(selected, op, scope, peers, progress);
            if (!targets.length) return null;
            return (
              <Button
                key={op}
                disabled={busy}
                size="sm"
                variant="ghost"
                aria-label={"批量" + actions[op]}
                title={actions[op] + " " + targets.length + " 项"}
                onClick={() => start(op, targets)}
              >
                {op === "recover" ? "恢复" : actions[op]}
              </Button>
            );
          })}
          <Button
            className="ml-auto"
            size="sm"
            variant="ghost"
            disabled={busy}
            onClick={() => choose([])}
          >
            取消选择
          </Button>
        </div>
      ) : note ? (
        <span role="status" className="truncate text-xs" title={note}>
          {note}
        </span>
      ) : null}
      <Dialog
        open={!!plan}
        onOpenChange={(v) => {
          if (!v && !busy) review(null);
        }}
      >
        {plan && (
          <DialogContent
            finalFocus={focus.opener}
            className="grid-cols-[minmax(0,1fr)]"
          >
            <DialogHeader>
              <DialogTitle>
                {actions[plan.op]}（{plan.targets.length}）
              </DialogTitle>
              <DialogDescription className="break-all">
                {confirmation(plan)}
              </DialogDescription>
            </DialogHeader>
            <ul className="space-y-2 max-h-[34dvh] overflow-auto text-sm">
              {plan.targets.map(({ item, key, recipients }) => (
                <li key={item.uid} className="break-all">
                  {item.outgoing ? "发送给 " : "来自 "}
                  {peers[key] ? displayName(peers[key]) : "离线联系人"} ·{" "}
                  {item.folder ? "[文件夹] " : ""}
                  {item.file.name} ·{" "}
                  {item.file.size ? formatSize(item.file.size) : "大小待确认"}
                  {recipients && (
                    <small className="block">
                      仅处理 {recipients.map((d) => d.member.nick).join("、")}
                    </small>
                  )}
                  {item.group_share && !item.outgoing && (
                    <small className="block">
                      群成员 ·{" "}
                      {peers[key]?.seat?.room.members.find(
                        (m) => m.id === item.group_share?.member,
                      )?.nick ?? "待核对"}{" "}
                      · {item.addr?.split(":")[0]}
                    </small>
                  )}
                </li>
              ))}
            </ul>
            <DialogFooter>
              <Button
                variant="outline"
                disabled={busy}
                onClick={() => review(null)}
              >
                返回
              </Button>
              <Button
                variant={
                  ["cancel", "cancelWaiting", "reject"].includes(plan.op)
                    ? "destructive"
                    : "default"
                }
                disabled={busy}
                onClick={() => void run(plan.op, plan.targets, plan.directory)}
              >
                {busy ? "正在处理…" : "确认" + actions[plan.op]}
              </Button>
            </DialogFooter>
          </DialogContent>
        )}
      </Dialog>
    </>
  );
}
