import { useDialogFocus } from "@/hooks/useDialogFocus";
import { useState } from "react";
import {
  Download,
  ListChecks,
  ListRestart,
  Pause,
  Play,
  X,
  RotateCcw,
} from "lucide-react";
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
import { formatSize } from "./Transfers";
import {
  BATCH_LIMIT,
  batchTargets,
  selectable,
  type Operation,
  type Target,
} from "./batchTargets";
import { runBatch, type BatchPlan } from "./batchActions";

const actions = {
  accept: "接收",
  pause: "暂停",
  continue: "继续",
  cancel: "取消任务",
  retry: "重试",
  recover: "恢复中断任务",
};
const icons = {
  accept: Download,
  pause: Pause,
  continue: Play,
  cancel: X,
  retry: RotateCcw,
  recover: ListRestart,
};

function BatchShortcuts({
  scope,
  busy,
  targetsFor,
  start,
}: {
  scope: string;
  busy: boolean;
  targetsFor: (op: Operation) => Target[];
  start: (op: Operation, targets: Target[]) => void;
}) {
  const recovery = targetsFor("recover");
  const pause = targetsFor("pause");
  const resume = targetsFor("continue");
  const retry =
    scope === "failed"
      ? targetsFor("retry").filter(
          (r) =>
            r.recipients ||
            r.item.stage === "failed" ||
            r.item.stage === "expired",
        )
      : [];
  const cancel = ["waiting", "offline"].includes(scope)
    ? targetsFor("cancel")
    : [];

  return (
    <>
      {!!pause.length && (
        <Button
          size="sm"
          variant="ghost"
          disabled={busy}
          onClick={() => start("pause", pause)}
        >
          全部暂停
        </Button>
      )}
      {!!resume.length && (
        <Button
          size="sm"
          variant="ghost"
          disabled={busy}
          onClick={() => start("continue", resume)}
        >
          全部继续
        </Button>
      )}
      {!!retry.length && (
        <Button
          size="sm"
          variant="outline"
          disabled={busy}
          onClick={() => start("retry", retry)}
        >
          重试失败任务
        </Button>
      )}
      {!!cancel.length && (
        <Button
          size="sm"
          variant="outline"
          disabled={busy}
          onClick={() => start("cancel", cancel)}
        >
          取消等待任务
        </Button>
      )}
      {!!recovery.length && (
        <Button
          size="sm"
          variant="outline"
          disabled={busy}
          onClick={() => start("recover", recovery)}
        >
          <ListRestart />
          恢复中断任务（{recovery.length}）
        </Button>
      )}
    </>
  );
}

export function TransferBatch({
  scope,
  rows,
  picked,
  choose,
}: {
  scope: string;
  rows: TransferRecord[];
  picked: string[] | null;
  choose: (v: string[] | null) => void;
}) {
  const peers = useSession((s) => s.peers);
  const directory = useSession((s) => s.directory);
  const [busy, lock] = useState(false);
  const [note, report] = useState("");
  const focus = useDialogFocus();
  const [plan, review] = useState<BatchPlan | null>(null);
  const progress = useSession((s) => s.progressByMember);
  const available = rows.filter((r) => selectable(r, peers, scope, progress));
  const selectedIds = new Set(picked);
  const selected = picked
    ? available.filter((record) => selectedIds.has(record.item.uid))
    : [];
  function forAction(list: TransferRecord[], op: Operation) {
    return batchTargets(list, op, scope, peers, progress);
  }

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
      choose(null);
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
      <div className="bulk-tools">
        {picked === null ? (
          <>
            <Button
              disabled={busy || !available.length}
              variant="ghost"
              size="sm"
              onClick={() => {
                choose([]);
                report("");
              }}
            >
              <ListChecks />
              批量操作
            </Button>
            <BatchShortcuts
              scope={scope}
              busy={busy}
              targetsFor={(op) => forAction(rows, op)}
              start={start}
            />
          </>
        ) : (
          <>
            <label className="flex gap-1.5 items-center text-xs">
              <input
                type="checkbox"
                disabled={busy}
                checked={
                  selected.length > 0 &&
                  selected.length === Math.min(BATCH_LIMIT, available.length)
                }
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
            {(["accept", "pause", "continue", "retry", "cancel"] as const).map(
              (op) => {
                const targets = forAction(selected, op);
                const Icon = icons[op];
                return (
                  <Button
                    key={op}
                    disabled={busy || !targets.length}
                    size="sm"
                    variant="ghost"
                    aria-label={"批量" + actions[op]}
                    title={actions[op] + " " + targets.length + " 项"}
                    onClick={() => start(op, targets)}
                  >
                    <Icon />
                    {actions[op]}
                  </Button>
                );
              },
            )}
            <Button
              size="sm"
              variant="ghost"
              disabled={busy}
              onClick={() => choose(null)}
            >
              完成
            </Button>
          </>
        )}
        {note && (
          <span role="status" className="truncate text-xs" title={note}>
            {note}
          </span>
        )}
      </div>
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
                {plan.op === "accept"
                  ? "接收至 " +
                    plan.directory +
                    "。同名文件和文件夹自动编号，断点校验通过后继续接收。请核对每项来源。"
                  : plan.op === "cancel"
                    ? "将停止所列任务，待接收的邀请会被拒绝。主动取消不会保存新断点。"
                    : "发送任务会重新邀请所列联系人。收到的群附件会重试接收至 " +
                      plan.directory +
                      "，同名自动编号。没有匹配断点时将从头接收。"}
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
                variant={plan.op === "cancel" ? "destructive" : "default"}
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
