import { useState, useEffect, useCallback, useRef } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import {
  Clock3,
  Trash2,
  Pencil,
  Send,
  Paperclip,
  FolderPlus,
  FileText,
  Folder,
  MessageSquareText,
  X,
  Search,
} from "lucide-react";
import { Button } from "@/components/ui/button";
import { Textarea } from "@/components/ui/textarea";
import {
  Dialog,
  DialogContent,
  DialogTitle,
  DialogHeader,
  DialogDescription,
  DialogFooter,
} from "@/components/ui/dialog";
import { formatSize } from "./Transfers";
import { Input } from "@/components/ui/input";
import {
  type Contact,
  displayName,
  peerInfo,
  useSession,
  canFolders,
} from "./session";
import "./outbox.css";
import { groupTasks, RoomTextControls, type RoomTask } from "./RoomTextTasks";
const statuses = {
  waiting: "等待上线",
  changed: "源文件已变更或不可用，请重新选择",
  manual: "等我手动发送",
  expired: "已过期，不会发送",
  sending: "正在提交",
  failed: "提交失败，已停止",
  unknown: "上次提交结果未知，请核对聊天记录",
};
type Attachment = { size: number; items?: number | null; attempts: number };
type Preview = Omit<Attachment, "attempts"> & { token: string; name: string };
export type Item = {
  key: string;
  file?: Attachment | null;
  id: number;
  body: string;
  state: keyof typeof statuses;
  expires?: number | null;
};
export function ready(p: Contact | undefined, item: Item) {
  if (!p?.online || p.changed) return false;
  if (!item.file) return !!p.fingerprint || !!p.native_chat;
  if (item.file.items) return canFolders(p);
  return !!p.fingerprint || !!p.native_file_port;
}
export function describe(p: Contact | undefined, item: Item) {
  if (item.file && item.state === "sending")
    return "已提交 · 进度见文件传输中心";
  if (item.state !== "waiting" && item.state !== "manual")
    return statuses[item.state];
  if (p?.changed) return "设备身份已变化，已停止投递";
  if (!p) return "未找到原联系人";
  if (p.online && !ready(p, item))
    return item.file
      ? item.file.items
        ? "等待文件夹通道"
        : "等待文件通道"
      : "等待文字通道";
  if (item.state === "manual") return statuses.manual;
  if (item.file?.attempts) return "上次传输中断 · 等待重新邀请";
  return p.online ? "等待下次上线" : statuses.waiting;
}
function FileSize({ file }: { file: Attachment | Preview }) {
  return (
    <span className="whitespace-nowrap">
      {file.items ? file.items + " 项 · " : null}
      {formatSize(file.size)}
    </span>
  );
}
export default function Outbox({
  person,
  close,
}: {
  person?: Contact;
  close: () => void;
}) {
  const key = person?.key;
  const peers = useSession((s) => s.peers);
  const [query, search] = useState("");
  const [chosen, choose] = useState<Preview[]>([]);
  const [picking, setPicking] = useState(false);
  const adding = chosen.length > 0;
  const [items, setItems] = useState<Item[]>([]);
  const [tasks, setTasks] = useState<RoomTask[]>([]);
  const [body, setBody] = useState("");
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);
  const [editing, edit] = useState<number | null>(null);
  const [ttl, setTtl] = useState(0);
  const [manual, setManual] = useState(!!person?.online);
  const [cancel, setCancel] = useState<number[]>([]);
  const waiting = items.filter(
    (i) => i.state === "waiting" || i.state === "manual",
  );
  const serial = useRef(0);
  const needle = query.trim().toLowerCase();
  const groups = groupTasks(tasks, needle);
  const shown = needle
    ? items.filter(
        (i) =>
          i.body.toLowerCase().includes(needle) ||
          (peers[i.key] &&
            displayName(peers[i.key]).toLowerCase().includes(needle)),
      )
    : items;
  async function pick(folder: boolean) {
    setError("");
    setPicking(true);
    setBusy(true);
    try {
      const incoming = await invoke<Preview[]>("pick_pending", { folder });
      if (!incoming.length) return;
      if (incoming.length + chosen.length + items.length > 32)
        throw Error("当前会话最多保留 32 项，请减少选择");
      if (!chosen.length) {
        setManual(true);
        setTtl(86400);
      }
      choose((old) => [...old, ...incoming]);
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
      setPicking(false);
    }
  }
  const load = useCallback(async () => {
    const request = ++serial.current;
    try {
      const [rows, rooms] = await Promise.all([
        key
          ? invoke<Item[]>("queued_texts", { key })
          : invoke<Item[]>("all_queued"),
        key ? [] : invoke<RoomTask[]>("room_text_tasks"),
      ]);
      if (request === serial.current) {
        setItems(rows);
        setTasks(rooms ?? []);
      }
    } catch (e) {
      if (request === serial.current) setError(String(e));
    }
  }, [key]);
  useEffect(() => {
    const sub = listen<string>("utalk-outbox", (e) => {
      if (!key || e.payload === key) void load();
    });
    void load();
    return () => {
      serial.current++;
      void sub.then((off) => off());
    };
  }, [key, load]);
  useEffect(() => {
    const times = waiting.map((i) => i.expires).filter((x): x is number => !!x);
    if (!times.length) return;
    const id = window.setTimeout(
      () => void load(),
      Math.max(1000, Math.min(...times) * 1000 - Date.now() + 100),
    );
    return () => window.clearTimeout(id);
  }, [items, load]);
  function start(item?: Item) {
    edit(item?.id ?? null);
    choose([]);
    setBody(item?.body ?? "");
    setManual(item ? item.state === "manual" : !!person?.online);
    setTtl(item ? -1 : 0);
    setError("");
    setCancel([]);
  }
  async function update(command: string, args: Record<string, unknown>) {
    setError("");
    setBusy(true);
    try {
      await invoke(command, { key, ...args });
      if (
        command === "enqueue_text" ||
        command === "enqueue_files" ||
        args.id === editing ||
        command === "cancel_pending_texts"
      )
        start();
      setCancel([]);
    } catch (e) {
      setError(String(e));
    } finally {
      await load();
      setBusy(false);
    }
  }
  return (
    <Dialog
      open
      onOpenChange={(v) => {
        if (!v) close();
      }}
    >
      <DialogContent className="outbox-dialog">
        <DialogHeader>
          <DialogTitle className="flex gap-2 items-center">
            <Clock3 className="text-primary size-5" />
            {person ? "待发送消息" : "待发送中心"}
            <span className="queue-count">
              {items.length + tasks.length}
              {person ? " / 32" : ""}
            </span>
          </DialogTitle>
          <DialogDescription>
            {person ? (
              <>
                {displayName(person)} · 保存在本机，双方同时在线时可发送。
                {person.nwt_uid
                  ? "内网通设备标识未经验证，请勿排队发送敏感内容。"
                  : ""}
              </>
            ) : (
              "管理单聊待发和群文字补发。群文字按待处理人数计数，群附件请在文件传输中心查看。"
            )}
          </DialogDescription>
        </DialogHeader>
        {!person && (
          <label className="relative">
            <Search className="absolute top-2.5 left-3 size-4 text-muted-foreground" />
            <Input
              className="pl-9"
              type="search"
              aria-label="搜索待发送"
              placeholder="搜索群名、联系人、文字或文件名"
              value={query}
              onChange={(e) => search(e.target.value)}
            />
          </label>
        )}
        {shown.length === 0 && !groups.length ? (
          <p className="queue-empty">
            {needle ? "没有匹配的待发项目" : "暂无待发送消息"}
          </p>
        ) : (
          <ul className="queue-list" aria-label="待发送列表">
            {groups.map((rows) => (
              <li key={"group-" + rows[0].id} className="queue-row">
                <RoomTextControls rows={rows} refresh={load} full />
              </li>
            ))}
            {shown.map((item) => {
              const target = person ?? peers[item.key];
              const Icon = item.file
                ? item.file.items
                  ? Folder
                  : FileText
                : MessageSquareText;
              return (
                <li key={item.id} className="queue-row">
                  <span className="queue-kind">
                    <Icon />
                  </span>
                  <div className="min-w-0 flex-1">
                    {!person && (
                      <strong className="block truncate text-primary">
                        {target ? displayName(target) : "原联系人不可用"}
                      </strong>
                    )}
                    <div className="queue-name">{item.body}</div>
                    <small
                      className={
                        ["changed", "failed", "unknown"].includes(item.state)
                          ? "text-destructive"
                          : "text-muted-foreground"
                      }
                    >
                      {item.file && (
                        <>
                          <FileSize file={item.file} /> ·{" "}
                        </>
                      )}
                      {describe(target, item)}
                      {item.expires &&
                      !["expired", "sending"].includes(item.state)
                        ? " · " +
                          new Date(item.expires * 1000).toLocaleString() +
                          " 到期"
                        : ""}
                    </small>
                  </div>
                  {person &&
                    !item.file &&
                    !adding &&
                    ["manual", "waiting"].includes(item.state) &&
                    !person.changed && (
                      <Button
                        variant="ghost"
                        size="icon"
                        aria-label="编辑待发送"
                        disabled={busy}
                        onClick={() => start(item)}
                      >
                        <Pencil />
                      </Button>
                    )}
                  {target &&
                    ready(target, item) &&
                    ["manual", "waiting", "failed"].includes(item.state) && (
                      <Button
                        variant="ghost"
                        size="icon"
                        disabled={busy || editing !== null}
                        aria-label="立即发送"
                        title="立即发送"
                        onClick={() =>
                          void update("submit_queued", {
                            key: target.key,
                            peer: peerInfo(target),
                            id: item.id,
                          })
                        }
                      >
                        <Send />
                      </Button>
                    )}
                  <Button
                    size="icon"
                    variant="ghost"
                    disabled={busy || item.state === "sending"}
                    aria-label={
                      ["waiting", "manual"].includes(item.state)
                        ? "取消待发送"
                        : "移除记录"
                    }
                    onClick={() =>
                      void update("cancel_queued", {
                        key: item.key ?? key,
                        id: item.id,
                      })
                    }
                  >
                    <Trash2 />
                  </Button>
                </li>
              );
            })}
          </ul>
        )}
        {person &&
          (cancel.length > 0 ? (
            <div className="flex items-center gap-2 text-sm">
              取消选中的 {cancel.length} 项待发送任务？
              <Button variant="outline" size="sm" onClick={() => setCancel([])}>
                返回
              </Button>
              <Button
                disabled={busy}
                size="sm"
                variant="destructive"
                onClick={() =>
                  void update("cancel_pending_texts", { ids: cancel })
                }
              >
                确认取消
              </Button>
            </div>
          ) : (
            waiting.length > 1 && (
              <Button
                variant="outline"
                size="sm"
                disabled={busy}
                onClick={() => setCancel(waiting.map((i) => i.id))}
              >
                批量取消待发送（{waiting.length}）
              </Button>
            )
          ))}
        {person && !person.changed && (
          <>
            {editing === null && (
              <div className="flex gap-2 flex-wrap items-center">
                <Button
                  variant="outline"
                  size="sm"
                  disabled={busy || !!body.trim()}
                  onClick={() => void pick(false)}
                >
                  <Paperclip />
                  添加文件
                </Button>
                <Button
                  variant="outline"
                  size="sm"
                  disabled={busy || !!body.trim()}
                  onClick={() => void pick(true)}
                >
                  <FolderPlus />
                  添加文件夹
                </Button>
                <span className="text-xs text-muted-foreground">
                  {picking
                    ? "正在校验内容…"
                    : adding
                      ? "已选 " + chosen.length + " 项"
                      : "文字和附件分开添加"}
                </span>
              </div>
            )}
            {adding ? (
              <div className="grid gap-2">
                <ul className="queue-list" aria-label="待确认附件">
                  {chosen.map((file) => (
                    <li key={file.token} className="queue-row">
                      <span className="queue-kind">
                        {file.items ? <Folder /> : <FileText />}
                      </span>
                      <div className="flex-1 min-w-0">
                        <div className="queue-name">{file.name}</div>
                        <small>
                          <FileSize file={file} />
                        </small>
                      </div>
                      <Button
                        size="icon"
                        variant="ghost"
                        aria-label={"移除 " + file.name}
                        disabled={busy}
                        onClick={() => {
                          if (chosen.length === 1) start();
                          else
                            choose(
                              chosen.filter((f) => f.token !== file.token),
                            );
                        }}
                      >
                        <X />
                      </Button>
                    </li>
                  ))}
                </ul>
                <p className="text-xs text-muted-foreground">
                  只记录本机路径和内容摘要，发送前重新校验。
                  {manual
                    ? "对方上线后需在待发送中心手动发出邀请。"
                    : "对方上线后自动邀请，连接中断时最多再邀请两次。接收方仍需确认。"}
                </p>
              </div>
            ) : (
              <Textarea
                placeholder="写下对方上线后要发送的文字"
                maxLength={4096}
                value={body}
                disabled={busy}
                onChange={(e) => setBody(e.target.value)}
              />
            )}
            <div className="flex gap-2 flex-wrap items-center text-sm">
              <select
                aria-label="发送方式"
                className="rounded-md border p-2 flex-1"
                disabled={busy}
                value={manual ? "manual" : "auto"}
                onChange={(e) => setManual(e.target.value === "manual")}
              >
                <option value="auto">下次上线自动发送</option>
                <option value="manual">仅手动发送</option>
              </select>
              <select
                aria-label="有效期"
                className="rounded-md border p-2 flex-1"
                value={ttl}
                disabled={busy}
                onChange={(e) => setTtl(Number(e.target.value))}
              >
                {editing !== null && <option value={-1}>保留原有效期</option>}
                <option value={0}>长期有效</option>
                <option value={3600}>1 小时内</option>
                <option value={86400}>24 小时内</option>
                <option value={604800}>7 天内</option>
              </select>
            </div>
          </>
        )}
        {error && (
          <p role="alert" className="text-sm text-destructive">
            {error}
          </p>
        )}
        <DialogFooter>
          <Button variant="outline" onClick={close}>
            关闭
          </Button>
          {editing !== null && (
            <Button variant="outline" onClick={() => start()}>
              取消编辑
            </Button>
          )}
          {person && !person.changed && (
            <Button
              disabled={
                (!body.trim() && !adding) ||
                busy ||
                (editing === null
                  ? items.length + (chosen.length || 1) > 32
                  : !waiting.some((i) => i.id === editing))
              }
              onClick={() =>
                adding
                  ? void update("enqueue_files", {
                      peer: peerInfo(person),
                      tokens: chosen.map((f) => f.token),
                      schedule: { manual, ttl },
                    })
                  : void update("enqueue_text", {
                      peer: peerInfo(person),
                      text: body,
                      schedule: {
                        id: editing,
                        manual,
                        ttl: ttl === -1 ? null : ttl,
                      },
                    })
              }
            >
              <Clock3 />
              {editing !== null
                ? "保存修改"
                : adding
                  ? "确认加入待发送"
                  : "加入待发送"}
            </Button>
          )}
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}
