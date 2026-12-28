import { desktopEvents } from "@/api/events";
import { useEffect, useState } from "react";
import { Bell, Pin, PinOff, Check, X } from "lucide-react";
import {
  Dialog,
  DialogContent,
  DialogHeader,
  DialogTitle,
  DialogDescription,
  DialogFooter,
} from "@/components/ui/dialog";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { displayName, useSession, useView } from "@/stores/session";
import {
  mark,
  refreshMarks,
  refreshPhrases,
  usePersonal,
  type Mark,
} from "@/stores/personal";

const fail = (e: unknown) => useSession.setState({ error: String(e) });
export function Pinned({ thread }: { thread: string }) {
  const row = usePersonal((s) =>
    s.marks.find((m) => m.pinned && m.key === thread),
  );
  if (!row) return null;
  return (
    <div className="personal-pin">
      <button
        title="定位到置顶消息"
        onClick={() => void useView.getState().locate(thread, row.id)}
      >
        <Pin size={15} />
        <b>个人置顶</b>
        <span className="truncate">{row.excerpt || "[附件]"}</span>
      </button>
      <Button
        size="icon-sm"
        variant="ghost"
        aria-label="取消置顶"
        onClick={() =>
          void mark(thread, row.id, { kind: "pin", pinned: false }).catch(fail)
        }
      >
        <PinOff />
      </Button>
    </div>
  );
}
export function Schedule({
  thread,
  id,
  close,
}: {
  thread: string;
  id: number;
  close: () => void;
}) {
  const due = usePersonal(
    (s) =>
      s.marks.find((m) => !m.action && m.key === thread && m.id === id)?.due,
  );
  const [custom, set] = useState("");
  const [error, report] = useState("");
  const [busy, wait] = useState(false);
  async function apply(at: number | null) {
    if (at !== null && (!Number.isFinite(at) || at <= Date.now())) {
      report("请选择未来的提醒时间");
      return;
    }
    wait(true);
    try {
      await mark(thread, id, { kind: "remind", due: at });
      close();
    } catch (e) {
      report(String(e));
      wait(false);
    }
  }
  return (
    <Dialog
      open
      onOpenChange={(v) => {
        if (!v && !busy) close();
      }}
    >
      <DialogContent className="action-dialog">
        <DialogHeader>
          <DialogTitle>稍后提醒</DialogTitle>
          <DialogDescription>
            {due
              ? "已设置于 " + new Date(due).toLocaleString() + " 提醒。"
              : "仅提醒我自己。"}{" "}
            完全退出后，到期提醒会在下次打开时显示。
          </DialogDescription>
        </DialogHeader>
        <div className="flex flex-wrap gap-2">
          {[5, 15, 30, 60].map((n) => (
            <Button
              key={n}
              variant="outline"
              disabled={busy}
              onClick={() => void apply(Date.now() + n * 60000)}
            >
              {n === 60 ? "1 小时后" : n + " 分钟后"}
            </Button>
          ))}
        </div>
        <label>
          自定义时间
          <Input
            type="datetime-local"
            value={custom}
            onChange={(e) => set(e.target.value)}
          />
        </label>
        {error && (
          <p className="file-error" role="alert">
            {error}
          </p>
        )}
        <DialogFooter>
          {!!due && (
            <Button
              disabled={busy}
              variant="outline"
              onClick={() => void apply(null)}
            >
              取消提醒
            </Button>
          )}
          <Button
            disabled={busy || !custom}
            onClick={() => void apply(new Date(custom).getTime())}
          >
            设置提醒
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}
function reminderKey(mark: Mark) {
  return (mark.action ? "a" : "r") + mark.id + "-" + mark.due;
}

export function Reminders({ onJump }: { onJump: () => void }) {
  const { marks, error } = usePersonal();
  const [open, show] = useState(false);
  const [toast, setToast] = useState<Set<string>>();
  const [failure, report] = useState("");
  const peers = useSession((s) => s.peers);
  useEffect(() => {
    let mounted = true;
    // Loading history (including an archive) refreshes the badge only. A
    // live reminder event may also be an MCP task with no deadline.
    async function notify() {
      const due = () => usePersonal.getState().marks.filter((m) => m.notified);
      const prior = new Set(due().map(reminderKey));
      await refreshMarks();
      const arrived = due()
        .map(reminderKey)
        .filter((key) => !prior.has(key));
      if (mounted && arrived.length) setToast(new Set(arrived));
    }
    const listeners = [
      desktopEvents.reminder(() => void notify()),
      desktopEvents.openReminders(() => {
        if (
          mounted &&
          !document.querySelector('[role="dialog"]:not([data-closed])')
        ) {
          setToast(undefined);
          show(true);
        }
      }),
    ];
    void Promise.all(listeners)
      .then(() => {
        if (mounted) void refreshMarks();
      })
      .catch(fail);
    void refreshPhrases().catch(fail);
    window.addEventListener("focus", refreshMarks);
    return () => {
      mounted = false;
      window.removeEventListener("focus", refreshMarks);
      for (const l of listeners) void l.then((off) => off()).catch(fail);
    };
  }, []);
  const reminders = marks.filter((r) => r.action || r.due !== null);
  const pending = reminders.filter((r) => r.notified);
  const arrived = pending.filter((m) => toast?.has(reminderKey(m))).length;
  useEffect(() => {
    if (!toast) return;
    const timer = setTimeout(() => setToast(undefined), 9000);
    return () => clearTimeout(timer);
  }, [toast]);
  function openList() {
    report("");
    show(true);
    setToast(undefined);
  }
  function jump(row: Mark) {
    show(false);
    onJump();
    void useView.getState().locate(row.key, row.id);
  }
  return (
    <>
      <Button
        size="icon"
        variant="ghost"
        aria-label="消息提醒"
        aria-pressed={open}
        title="消息提醒与待办"
        onClick={openList}
      >
        <Bell />
        {pending.length > 0 && (
          <span className="nav-count">{pending.length}</span>
        )}
      </Button>
      {arrived > 0 && !open && (
        <div role="status" className="due-toast">
          <button onClick={openList}>
            <Bell size={16} />
            {arrived} 条消息到了提醒时间 · 查看
          </button>
          <button aria-label="收起提醒" onClick={() => setToast(undefined)}>
            <X size={16} />
          </button>
        </div>
      )}
      {open && (
        <Dialog open onOpenChange={show}>
          <DialogContent className="action-dialog">
            <DialogHeader>
              <DialogTitle>
                消息提醒{reminders.some((r) => r.action) ? "与待办" : ""}
              </DialogTitle>
              <DialogDescription>
                点击待办或提醒可定位原消息。完成后将从本机列表移除。
              </DialogDescription>
            </DialogHeader>
            <div className="phrase-list">
              {reminders.map((r) => (
                <div key={(r.action ? "a" : "r") + r.id}>
                  <button className="phrase-insert" onClick={() => jump(r)}>
                    <small>
                      {r.action ? "待办 · " : ""}
                      {r.notified ? "已到期 · " : ""}
                      {r.due
                        ? new Date(r.due).toLocaleString()
                        : "无截止时间"}{" "}
                      · {peers[r.key] ? displayName(peers[r.key]) : "本地会话"}
                    </small>
                    {r.action && <b className="wrap-anywhere">{r.action}</b>}
                    <span>{r.excerpt || "[附件]"}</span>
                  </button>
                  <Button
                    variant="ghost"
                    aria-label={r.action ? "完成待办" : "完成提醒"}
                    size="icon-sm"
                    title={r.action ? "完成待办" : "完成提醒"}
                    onClick={() =>
                      void mark(
                        r.key,
                        r.id,
                        r.action
                          ? { kind: "finish_action" }
                          : {
                              kind: "remind",
                              due: null,
                            },
                      ).catch((e) => report(String(e)))
                    }
                  >
                    <Check />
                  </Button>
                </div>
              ))}
              {!reminders.length && (
                <p className="hint">暂无提醒。右键消息，选择「稍后提醒」。</p>
              )}
            </div>
            {(error || failure) && (
              <p role="alert" className="file-error">
                {failure || error}
              </p>
            )}
          </DialogContent>
        </Dialog>
      )}
    </>
  );
}
