import { transferApi } from "@/api/transfers";
import type { TransferRecord } from "@/types/session";
import type { Filter } from "@/types/transfers";
import { useSession } from "@/stores/session";
import {
  eligible,
  memberTargets,
  type Members,
  type Operation,
  type Target,
} from "./batchTargets";

async function actOnMembers(op: Operation, uid: string, targets: Members) {
  if (op === "retry" || op === "recover") {
    const sent = await transferApi.retryGroupBatch({
      uid,
      recipients: targets.map((recipient) => recipient.uid),
      interruptedOnly: op === "recover",
    });
    if (sent !== targets.length)
      throw Error(`已邀请 ${sent}/${targets.length} 人，请查看成员回执`);
    return;
  }
  const failed: string[] = [];
  for (const recipient of targets) {
    try {
      if (
        op === "cancelWaiting" ||
        (op === "cancel" && recipient.status !== "pending")
      )
        await transferApi.cancelGroupJob({ uid, recipient: recipient.uid });
      else if (op === "cancel")
        await transferApi.cancel({ uid: recipient.uid });
      else
        await transferApi.pause({ uid: recipient.uid, paused: op === "pause" });
    } catch {
      failed.push(recipient.member.nick);
    }
  }
  if (failed.length) throw Error(failed.join("、") + " 的任务状态已变化");
}

async function applyAction(op: Operation, { item, key }: TransferRecord) {
  const uid = item.uid;
  if (op === "accept") return transferApi.accept({ uid, collision: "rename" });
  if (op === "cancel" || op === "reject") return transferApi.cancel({ uid });
  if (op === "cancelWaiting") throw Error("群成员任务已变化");
  if (op === "pause" || op === "continue")
    return transferApi.pause({ uid, paused: op === "pause" });
  if (item.outgoing) return transferApi.retry({ uid, key });
  await transferApi.retryGroupFile({ uid });
  return transferApi.accept({ uid, collision: "rename" });
}

export type BatchPlan = { op: Operation; targets: Target[]; directory: string };

// 逐项执行时重新读取当前状态，避免在确认后误操作已变化的任务。
async function executeTarget(
  op: Operation,
  target: Target,
  scope: Filter["status"],
  confirmedDir: string,
) {
  const state = useSession.getState();
  if (
    !target.item.outgoing &&
    (op === "accept" || op === "retry" || op === "recover") &&
    state.directory !== confirmedDir
  )
    throw Error("接收目录已变化，请重新确认");
  const live =
    state.transfers.find((x) => x.item.uid === target.item.uid) ?? target;
  if (target.recipients) {
    const now = memberTargets(live, op, scope, state.progressByMember);
    if (
      live.key !== target.key ||
      !target.recipients.every((d) =>
        now.some((t) => t.uid === d.uid && t.status === d.status),
      )
    )
      throw Error("成员任务已变化，请重新确认");
    await actOnMembers(op, target.item.uid, target.recipients);
    return;
  }
  if (
    !eligible(live, op, state.peers) ||
    live.key !== target.key ||
    live.item.stage !== target.item.stage
  )
    throw Error("任务状态已变化");
  await applyAction(op, live);
}

export async function runBatch(
  { op, targets, directory }: BatchPlan,
  scope: Filter["status"],
) {
  let success = 0;
  const failures: string[] = [];
  for (const target of targets) {
    try {
      await executeTarget(op, target, scope, directory);
      success++;
    } catch (e) {
      failures.push(target.item.file.name + " · " + String(e));
    }
  }
  return (
    "已处理 " +
    success +
    " 项" +
    (failures.length
      ? "，" + failures.length + " 项未完成。" + failures[0]
      : "")
  );
}
