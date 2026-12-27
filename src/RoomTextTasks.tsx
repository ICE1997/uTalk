import { useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { UsersRound } from "lucide-react";
import { Button } from "@/components/ui/button";

export type RoomTask = {
  id: number;
  key: string;
  text: string;
  nick: string;
  member: string;
  room: string;
  at: number;
  status: "offline" | "failed";
  auto_until: number;
};

export function groupTasks(rows: RoomTask[], needle: string) {
  const groups = new Map<number, RoomTask[]>();
  for (const task of rows) {
    if (
      needle &&
      ![task.text, task.room, task.nick].some((value) =>
        value.toLowerCase().includes(needle),
      )
    )
      continue;
    const group = groups.get(task.id);
    if (group) group.push(task);
    else groups.set(task.id, [task]);
  }
  return Array.from(groups.values());
}

export function RoomTextControls({
  rows,
  refresh,
  full = false,
}: {
  rows: RoomTask[];
  refresh: () => void;
  full?: boolean;
}) {
  const [picked, select] = useState<string[]>([]);
  const [confirm, ask] = useState<"retry" | "cancel">();
  const [busy, lock] = useState(false);
  const [result, show] = useState("");
  const [now, tick] = useState(Date.now);
  const expires = rows.find((r) => r.auto_until > now)?.auto_until;
  useEffect(() => {
    if (!expires || expires <= now) return;
    const timer = setTimeout(
      () => tick(Date.now()),
      Math.max(1, expires - Date.now() + 1),
    );
    return () => clearTimeout(timer);
  }, [expires, now]);
  if (!rows.length) return null;
  const selected = rows.filter((r) => picked.includes(r.member));
  const valid = selected.length > 0 && selected.length === picked.length;
  const { key, id, room, text, at } = rows[0];
  async function apply() {
    if (!valid || busy || !confirm) return;
    lock(true);
    try {
      const n = await invoke<number>(
        confirm === "retry" ? "retry_room_text" : "cancel_room_text",
        {
          key,
          id,
          members: selected.map((t) => t.member),
        },
      );
      show(
        (confirm === "retry" ? "已提交 " : "已取消 ") +
          n +
          " / " +
          selected.length +
          " 人" +
          (n < selected.length ? "，请核对剩余成员的状态" : ""),
      );
      select([]);
    } catch (e) {
      show(String(e));
    } finally {
      ask(undefined);
      lock(false);
      refresh();
    }
  }
  return (
    <section
      aria-label="群文字补发"
      className="min-w-0 flex-1 rounded-lg bg-muted/50 px-3 py-2 text-sm"
    >
      <strong className="flex items-center gap-2 text-primary">
        <UsersRound className="size-4 shrink-0" />
        <span className="truncate">{full ? room : "群文字补发"}</span>
        {full && (
          <small className="ml-auto whitespace-nowrap font-normal text-muted-foreground">
            {new Date(at).toLocaleDateString()}
          </small>
        )}
      </strong>
      {full && (
        <p className="my-1 max-h-24 overflow-auto whitespace-pre-wrap wrap-anywhere">
          {text}
        </p>
      )}
      <div className="my-2 grid gap-1">
        {rows.map((r) => (
          <label
            key={r.member}
            className="flex flex-wrap items-center gap-x-2 gap-y-1"
          >
            <input
              type="checkbox"
              aria-label={"选择补发成员 " + r.nick}
              checked={picked.includes(r.member)}
              disabled={busy || !!confirm}
              onChange={(e) => {
                show("");
                select(
                  e.target.checked
                    ? [...picked, r.member]
                    : picked.filter((v) => v !== r.member),
                );
              }}
            />
            <span className="min-w-0 truncate">{r.nick}</span>
            <small className="text-muted-foreground">
              {r.status === "failed"
                ? "未确认 · 仅手动重试"
                : r.auto_until > now
                  ? "等待上线 · " +
                    new Date(r.auto_until).toLocaleString() +
                    " 前自动补发"
                  : r.auto_until
                    ? "自动补发已到期"
                    : "离线 · 仅手动补发"}
            </small>
          </label>
        ))}
      </div>
      {confirm && (
        <p className="mb-2 wrap-anywhere" role="status">
          {!valid
            ? "成员状态已变化，请返回重新选择。"
            : (confirm === "retry"
                ? "仅向以下成员重发原消息。结果未确认时可能重复，请先核对。"
                : "停止向以下成员补发，保留原消息。") +
              selected.map((t) => t.nick).join("、")}
        </p>
      )}
      <div className="flex flex-wrap items-center gap-2">
        {confirm ? (
          <>
            <Button
              size="sm"
              variant="outline"
              disabled={busy}
              onClick={() => {
                ask(undefined);
                if (!valid) select([]);
              }}
            >
              返回
            </Button>
            <Button size="sm" disabled={!valid || busy} onClick={apply}>
              {confirm === "retry" ? "确认补发" : "确认停止补发"}
            </Button>
          </>
        ) : (
          <>
            <Button
              size="sm"
              variant="outline"
              disabled={!selected.length}
              onClick={() => {
                select(selected.map((t) => t.member));
                ask("retry");
              }}
            >
              补发给所选成员
            </Button>
            <Button
              size="sm"
              variant="ghost"
              disabled={!selected.length}
              onClick={() => {
                select(selected.map((t) => t.member));
                ask("cancel");
              }}
            >
              停止补发
            </Button>
          </>
        )}
      </div>
      {result && (
        <p role="status" className="mt-2 wrap-anywhere text-xs">
          {result}
        </p>
      )}
    </section>
  );
}

// Mounted only while a message's member dialog is open.
export function MessageRetries({ thread, id }: { thread: string; id: number }) {
  const [tasks, setTasks] = useState<RoomTask[]>([]);
  const [error, fail] = useState("");
  const [revision, refresh] = useState(0);
  useEffect(() => {
    let live = true;
    let seq = 0;
    async function load() {
      const n = ++seq;
      try {
        const rows = await invoke<RoomTask[]>("room_text_tasks", {
          key: thread,
          id,
        });
        if (live && n === seq) {
          setTasks((rows ?? []).filter((t) => t.key === thread && t.id === id));
          fail("");
        }
      } catch (e) {
        if (live && n === seq) fail(String(e));
      }
    }
    const sub = listen<string>("utalk-outbox", (e) => {
      if (e.payload === thread) void load();
    });
    void load();
    return () => {
      live = false;
      void sub.then((off) => off());
    };
  }, [thread, id, revision]);
  if (error) return <small role="alert">{error}</small>;
  return (
    <RoomTextControls rows={tasks} refresh={() => refresh((x) => x + 1)} />
  );
}
