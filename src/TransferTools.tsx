import { useDialogFocus } from "./useDialogFocus";
import Outbox from "./Outbox";
import { wasInterrupted } from "./recovery";
import { useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import {
  Clock3,
  Gauge,
  Download,
  HardDrive,
  Trash2,
  ListChecks,
  ListRestart,
  Pause,
  Play,
  X,
  RotateCcw,
} from "lucide-react";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import {
  Dialog,
  DialogContent,
  DialogHeader,
  DialogDescription,
  DialogTitle,
  DialogFooter,
} from "@/components/ui/dialog";
import {
  useSession,
  inProgress,
  canFiles,
  displayName,
  type Contact,
  type TransferRecord,
  groupRecipients,
  type Transfer,
} from "./session";

import { formatSize } from "./Transfers";

type Limits = { parallel: number; uploadKib: number; downloadKib: number };
const defaults: Limits = { parallel: 3, uploadKib: 0, downloadKib: 0 };
type Entry = { name: string; bytes: number; modified: number };
type Inventory = { directory: string; entries: Entry[] };

function LimitsForm({ close }: { close: () => void }) {
  const [values, set] = useState<Limits | null>(null);
  const [busy, lock] = useState(false);
  const [error, report] = useState("");
  useEffect(() => {
    let live = true;
    void invoke<Limits>("transfer_limits")
      .then((l) => {
        if (live) set(l);
      })
      .catch((e) => {
        if (live) report(String(e));
      });
    return () => {
      live = false;
    };
  }, []);
  return (
    <form
      className="space-y-4"
      onSubmit={async (e) => {
        e.preventDefault();
        if (!values || busy) return;
        if (
          ![values.uploadKib, values.downloadKib].every(
            (v) =>
              Number.isInteger(v) && (v === 0 || (v >= 64 && v <= 1048576)),
          )
        )
          return report("限速请输入 0 或 64 至 1048576 的整数");
        lock(true);
        report("");
        try {
          await invoke("transfer_limits", { limits: values });
          close();
        } catch (e) {
          report(String(e));
        } finally {
          lock(false);
        }
      }}
    >
      <DialogHeader>
        <DialogTitle>传输设置</DialogTitle>
        <DialogDescription>
          同方向的文件和文件夹共用限速。输入 0 表示不限速。
        </DialogDescription>
      </DialogHeader>
      {values && (
        <fieldset disabled={busy} className="grid gap-3 text-sm">
          <label className="flex items-center justify-between">
            最大并发任务
            <select
              className="rounded-md border px-3 py-2"
              value={values.parallel}
              onChange={(e) =>
                set({ ...values, parallel: Number(e.target.value) })
              }
            >
              {[2, 3, 4, 5, 6, 7, 8].map((n) => (
                <option key={n} value={n}>
                  {n} 个
                </option>
              ))}
            </select>
          </label>
          {(["uploadKib", "downloadKib"] as const).map((key) => (
            <label key={key} className="flex items-center justify-between">
              {key === "uploadKib" ? "上传" : "下载"}限速 (KiB/s)
              <Input
                className="w-32"
                type="number"
                required
                min={0}
                max={1048576}
                value={Number.isNaN(values[key]) ? "" : values[key]}
                onChange={(e) =>
                  set({ ...values, [key]: e.target.valueAsNumber })
                }
              />
            </label>
          ))}
          <p className="text-xs text-muted-foreground">
            限速保存后立即生效。调低并发数不会中断正在传输的任务。
          </p>
        </fieldset>
      )}
      {error && (
        <p className="file-error" role="alert">
          {error}
        </p>
      )}
      <DialogFooter>
        <Button
          type="button"
          variant="ghost"
          disabled={busy}
          onClick={() => set(defaults)}
        >
          恢复默认
        </Button>
        <Button type="button" variant="outline" disabled={busy} onClick={close}>
          取消
        </Button>
        <Button type="submit" disabled={!values || busy}>
          保存传输设置
        </Button>
      </DialogFooter>
    </form>
  );
}

function Checkpoints() {
  const [inventory, set] = useState<Inventory>();
  const [picked, choose] = useState<string[]>([]);
  const [confirm, ask] = useState(false);
  const [busy, lock] = useState(false);
  const [note, report] = useState("");
  const [limit, show] = useState(50);
  const [refresh, reload] = useState(0);
  useEffect(() => {
    let live = true;
    void invoke<Inventory>("checkpoints")
      .then((v) => {
        if (live) set(v);
      })
      .catch((e) => {
        if (live) report(String(e));
      });
    return () => {
      live = false;
    };
  }, [refresh]);
  const entries = inventory?.entries ?? [];
  const marked = new Set(picked);
  const selected = entries.filter((e) => marked.has(e.name));
  const old = entries.filter(
    (e) => e.modified > 0 && e.modified <= Date.now() - 7 * 86400000,
  );
  const size = (items: Entry[]) =>
    formatSize(items.reduce((n, e) => n + e.bytes, 0));
  async function clean() {
    if (!inventory || busy) return;
    lock(true);
    try {
      const n = await invoke<number>("clean_checkpoints", {
        directory: inventory.directory,
        entries: selected,
      });
      report(
        "已清理 " +
          n +
          " 个断点" +
          (n === selected.length ? "" : "，有变化的文件已跳过"),
      );
    } catch (e) {
      report(String(e));
    } finally {
      lock(false);
      ask(false);
      choose([]);
      set(undefined);
      reload((v) => v + 1);
    }
  }
  return (
    <>
      <DialogHeader>
        <DialogTitle>断点管理</DialogTitle>
        <DialogDescription className="break-all">
          {inventory?.directory ?? "读取当前接收目录…"}
        </DialogDescription>
      </DialogHeader>
      {!!entries.length && (
        <div className="flex items-center justify-between text-sm">
          <strong>
            {entries.length} 个断点 · {size(entries)}
          </strong>
          <Button
            size="sm"
            variant="outline"
            disabled={!old.length || busy || confirm}
            onClick={() => choose(old.map((e) => e.name))}
          >
            选中 7 天前的断点
          </Button>
        </div>
      )}
      <div className="min-h-0 max-h-[36dvh] overflow-y-auto">
        {inventory && !entries.length && (
          <p className="p-4 text-center text-muted-foreground text-sm">
            当前目录没有可管理的断点
          </p>
        )}
        {entries.slice(0, limit).map((e) => (
          <label
            className="flex items-center gap-3 border-b py-2 text-sm"
            key={e.name}
          >
            <input
              type="checkbox"
              disabled={busy || confirm}
              checked={marked.has(e.name)}
              onChange={(ev) =>
                choose(
                  ev.target.checked
                    ? [...picked, e.name]
                    : picked.filter((n) => n !== e.name),
                )
              }
            />
            <span className="flex-1 min-w-0 truncate" title={e.name}>
              断点 {e.name.slice(7, 17)}
              <small className="block text-muted-foreground">
                {new Date(e.modified).toLocaleString("zh-CN")}
              </small>
            </span>
            {formatSize(e.bytes)}
          </label>
        ))}
        {entries.length > limit && (
          <Button size="sm" variant="ghost" onClick={() => show(limit + 50)}>
            加载更多断点
          </Button>
        )}
      </div>
      {note && (
        <p role="status" className="text-sm break-all">
          {note}
        </p>
      )}
      {!!entries.length && (
        <>
          <p className="text-xs text-muted-foreground">
            {confirm
              ? "清理后无法使用这些断点续传。已保存的成品不受影响。"
              : "时间较早的断点仍可能有效。只勾选不再需要的断点，接收中无法清理。"}
            {entries.length === 10000 ? "本次仅显示 10000 条。" : ""}
          </p>
          <DialogFooter>
            {confirm && (
              <Button
                disabled={busy}
                variant="outline"
                onClick={() => ask(false)}
              >
                返回
              </Button>
            )}
            <Button
              variant={confirm ? "destructive" : "outline"}
              disabled={busy || !selected.length}
              onClick={() => (confirm ? void clean() : ask(true))}
            >
              <Trash2 />
              {confirm ? "确认清理" : "清理所选"}（{selected.length} ·{" "}
              {size(selected)}）
            </Button>
          </DialogFooter>
        </>
      )}
    </>
  );
}

export function TransferTools() {
  const [panel, open] = useState<"limits" | "checkpoints" | "outbox" | null>(
    null,
  );
  return (
    <>
      <div className="flex gap-1 flex-wrap">
        <Button size="sm" variant="ghost" onClick={() => open("outbox")}>
          <Clock3 />
          待发送中心
        </Button>
        <Button size="sm" variant="ghost" onClick={() => open("limits")}>
          <Gauge />
          传输设置
        </Button>
        <Button size="sm" variant="ghost" onClick={() => open("checkpoints")}>
          <HardDrive />
          断点管理
        </Button>
      </div>
      {panel === "outbox" && <Outbox close={() => open(null)} />}
      <Dialog
        open={!!panel && panel !== "outbox"}
        onOpenChange={(v) => {
          if (!v) open(null);
        }}
      >
        <DialogContent className="grid-cols-[minmax(0,1fr)] max-h-[94dvh] overflow-auto">
          {panel === "limits" ? (
            <LimitsForm close={() => open(null)} />
          ) : (
            <Checkpoints />
          )}
        </DialogContent>
      </Dialog>
    </>
  );
}

type Operation =
  "accept" | "pause" | "continue" | "cancel" | "retry" | "recover";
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

function eligible(
  r: TransferRecord,
  op: Operation,
  peers: Record<string, Contact>,
) {
  const { key, item: t } = r;
  if (t.outgoing && key.startsWith("room:")) return false;
  if (op === "accept") {
    const peer = peers[key];
    if (t.outgoing || t.stage !== "waiting" || !peer || peer.changed)
      return false;
    if (!peer.seat)
      return (
        peer.online &&
        (!key.startsWith("nwt:") || !t.addr || t.addr === peer.addr)
      );
    const link = t.group_share;
    return !!(
      link &&
      peer.seat.native?.synced &&
      peer.seat.state === "active" &&
      peer.seat.room.members.some((m) => m.joined && m.id === link.member) &&
      Object.values(peers).some(
        (c) =>
          c.online &&
          !c.changed &&
          c.nwt_uid === link.member &&
          (!t.addr || t.addr === c.addr),
      )
    );
  }
  if (op === "pause" || op === "continue")
    return t.stage === "transferring" && !!t.paused === (op === "continue");
  if (op === "cancel") return inProgress(t);
  if (inProgress(t) || t.stage === "completed" || t.stage === "rejected")
    return false;
  if (op === "recover" && !wasInterrupted(t)) return false;
  const p = peers[key];
  if (!p || p.changed) return false;
  if (t.outgoing)
    return (
      !t.folder &&
      !!p.online &&
      canFiles(p) &&
      (!key.startsWith("nwt:") || !t.addr || t.addr === p.addr)
    );
  if (!t.group_share || !p.seat?.native?.synced || p.seat.state !== "active")
    return false;
  const sender = t.group_share.member;
  return (
    p.seat.room.members.some((m) => m.id === sender && m.joined) &&
    Object.values(peers).some(
      (c) => c.online && !c.changed && c.nwt_uid === sender,
    )
  );
}

type Members = ReturnType<typeof groupRecipients>;
type Target = TransferRecord & { recipients?: Members };
function memberTargets(
  r: TransferRecord,
  op: Operation,
  scope: string,
  progress: Record<string, Transfer>,
) {
  return groupRecipients(r).filter((d) => {
    const t = progress[d.uid!];
    const pending = d.status === "pending";
    if (scope === "waiting" && (!pending || (t && t.stage !== "waiting")))
      return false;
    if (scope === "active" && !pending) return false;
    if (!["all", "waiting", "active"].includes(scope) && scope !== d.status)
      return false;
    if (op === "pause" || op === "continue")
      return (
        pending &&
        t?.stage === "transferring" &&
        !!t.paused === (op === "continue")
      );
    if (op === "cancel" && pending) return true;
    if (!r.item.group_share?.durable) return false;
    if (op === "recover") return d.status === "interrupted";
    if (op === "cancel" || op === "retry")
      return ["failed", "interrupted", "offline"].includes(d.status);
    return false;
  });
}
export function selectable(
  r: TransferRecord,
  peers: Record<string, Contact>,
  scope: string,
  progress: Record<string, Transfer>,
) {
  return (
    eligible(r, "cancel", peers) ||
    eligible(r, "retry", peers) ||
    memberTargets(r, "cancel", scope, progress).length > 0
  );
}

async function actOnMembers(op: Operation, uid: string, targets: Members) {
  if (op === "retry" || op === "recover") {
    const sent = await invoke<number>("retry_group_batch", {
      uid,
      recipients: targets.map((d) => d.uid),
      interruptedOnly: op === "recover",
    });
    if (sent !== targets.length)
      throw Error(`已邀请 ${sent}/${targets.length} 人，请查看成员回执`);
    return;
  }
  const failed: string[] = [];
  for (const d of targets) {
    try {
      if (op === "cancel" && d.status !== "pending")
        await invoke("cancel_group_job", { uid, recipient: d.uid });
      else if (op === "cancel") await invoke("cancel_file", { uid: d.uid });
      else await invoke("pause_file", { uid: d.uid, paused: op === "pause" });
    } catch {
      failed.push(d.member.nick);
    }
  }
  if (failed.length) throw Error(failed.join("、") + " 的任务状态已变化");
}

async function applyAction(op: Operation, { item, key }: TransferRecord) {
  const uid = item.uid;
  if (op === "accept")
    return invoke("accept_file", { uid, collision: "rename" });
  if (op === "cancel") return invoke("cancel_file", { uid });
  if (op === "pause" || op === "continue")
    return invoke("pause_file", { uid, paused: op === "pause" });
  if (item.outgoing) return invoke("retry_file", { uid, key });
  await invoke("retry_group_file", { uid });
  return invoke("accept_file", { uid, collision: "rename" });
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
  const [plan, review] = useState<{
    op: Operation;
    targets: Target[];
    directory: typeof directory;
  } | null>(null);
  const progress = useSession((s) => s.progressByMember);
  const available = rows.filter((r) => selectable(r, peers, scope, progress));
  const selected = available.filter((r) => picked?.includes(r.item.uid));
  function forAction(list: TransferRecord[], op: Operation): Target[] {
    return list
      .flatMap((r): Target[] => {
        if (eligible(r, op, peers)) return [r];
        const recipients = memberTargets(r, op, scope, progress);
        return recipients.length ? [{ ...r, recipients }] : [];
      })
      .slice(0, 128);
  }
  const recovery = forAction(rows, "recover");
  const pause = forAction(rows, "pause");
  const resume = forAction(rows, "continue");
  const retry = forAction(rows, "retry").filter(
    (r) =>
      r.recipients || r.item.stage === "failed" || r.item.stage === "expired",
  );
  const cancel = forAction(rows, "cancel");
  async function run(
    op: Operation,
    targets: Target[],
    confirmedDir = directory,
  ) {
    if (busy) return;
    lock(true);
    report("");
    let success = 0;
    const failures: string[] = [];
    for (const r of targets) {
      try {
        const state = useSession.getState();
        if (
          !r.item.outgoing &&
          (op === "accept" || op === "retry" || op === "recover") &&
          state.directory !== confirmedDir
        )
          throw Error("接收目录已变化，请重新确认");
        const live =
          state.transfers.find((x) => x.item.uid === r.item.uid) ?? r;
        if (r.recipients) {
          const now = memberTargets(live, op, scope, state.progressByMember);
          if (
            live.key !== r.key ||
            !r.recipients.every((d) =>
              now.some((t) => t.uid === d.uid && t.status === d.status),
            )
          )
            throw Error("成员任务已变化，请重新确认");
          await actOnMembers(op, r.item.uid, r.recipients);
          success++;
          continue;
        }
        if (
          !eligible(live, op, state.peers) ||
          live.key !== r.key ||
          live.item.stage !== r.item.stage
        )
          throw Error("任务状态已变化");
        await applyAction(op, live);
        success++;
      } catch (e) {
        failures.push(r.item.file.name + " · " + String(e));
      }
    }
    report(
      "已处理 " +
        success +
        " 项" +
        (failures.length
          ? "，" + failures.length + " 项未完成。" + failures[0]
          : ""),
    );
    choose(null);
    review(null);
    lock(false);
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
            {scope === "failed" && !!retry.length && (
              <Button
                size="sm"
                variant="outline"
                disabled={busy}
                onClick={() => start("retry", retry)}
              >
                重试失败任务
              </Button>
            )}
            {["waiting", "offline"].includes(scope) && !!cancel.length && (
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
        ) : (
          <>
            <label className="flex gap-1.5 items-center text-xs">
              <input
                type="checkbox"
                disabled={busy}
                checked={
                  selected.length > 0 &&
                  selected.length === Math.min(128, available.length)
                }
                onChange={(e) =>
                  choose(
                    e.target.checked
                      ? available.slice(0, 128).map((r) => r.item.uid)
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
