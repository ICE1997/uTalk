import { useState, useEffect, useCallback, useRef } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { Clock3, Trash2, Pencil, Send } from "lucide-react";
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
import { type Contact, displayName, peerInfo } from "./session";
const statuses = {
  waiting: "等待上线",
  manual: "等我手动发送",
  expired: "已过期，不会发送",
  sending: "正在提交",
  failed: "提交失败，已停止",
  unknown: "上次提交结果未知，请核对聊天记录",
};
type Item = {
  id: number;
  body: string;
  state: keyof typeof statuses;
  expires?: number | null;
};
export default function Outbox({
  person,
  close,
}: {
  person: Contact;
  close: () => void;
}) {
  const key = person.key;
  const [items, setItems] = useState<Item[]>([]);
  const [body, setBody] = useState("");
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);
  const [editing, edit] = useState<number | null>(null);
  const [ttl, setTtl] = useState(0);
  const [manual, setManual] = useState(!!person.online);
  const [cancel, setCancel] = useState<number[]>([]);
  const waiting = items.filter(
    (i) => i.state === "waiting" || i.state === "manual",
  );
  const serial = useRef(0);
  const load = useCallback(async () => {
    const request = ++serial.current;
    try {
      const rows = await invoke<Item[]>("queued_texts", { key });
      if (request === serial.current) setItems(rows);
    } catch (e) {
      if (request === serial.current) setError(String(e));
    }
  }, [key]);
  useEffect(() => {
    const sub = listen<string>("utalk-outbox", (e) => {
      if (e.payload === key) void load();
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
    setBody(item?.body ?? "");
    setManual(item ? item.state === "manual" : !!person.online);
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
      <DialogContent className="max-h-[85dvh] overflow-y-auto">
        <DialogHeader>
          <DialogTitle>待发送消息</DialogTitle>
          <DialogDescription>
            保存在本机，重启后仍有效。选择自动发送时，uTalk 与「
            {displayName(person)}」重新建立连接后才会提交。
            {person.nwt_uid
              ? "内网通的设备标识未经身份验证，请勿排队发送敏感信息。"
              : ""}
          </DialogDescription>
        </DialogHeader>
        {items.length === 0 ? (
          <p className="text-sm text-muted-foreground">暂无待发送消息</p>
        ) : (
          <ul className="grid gap-2">
            {items.map((item) => (
              <li
                key={item.id}
                className="flex items-center gap-2 bg-muted/70 rounded-lg p-3"
              >
                <div className="min-w-0 flex-1">
                  <div className="whitespace-pre-wrap wrap-anywhere text-sm">
                    {item.body}
                  </div>
                  <small className="text-muted-foreground">
                    {statuses[item.state]}
                    {item.expires && item.state !== "expired"
                      ? " · " +
                        new Date(item.expires * 1000).toLocaleString() +
                        " 到期"
                      : ""}
                  </small>
                </div>
                {["manual", "waiting"].includes(item.state) &&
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
                {person.online &&
                  !person.changed &&
                  ["manual", "waiting", "failed"].includes(item.state) && (
                    <Button
                      variant="ghost"
                      size="icon"
                      disabled={busy || editing !== null}
                      aria-label="立即发送"
                      title="立即发送"
                      onClick={() =>
                        void update("submit_queued", {
                          peer: peerInfo(person),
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
                  onClick={() => void update("cancel_queued", { id: item.id })}
                >
                  <Trash2 />
                </Button>
              </li>
            ))}
          </ul>
        )}
        {cancel.length > 0 ? (
          <div className="flex items-center gap-2 text-sm">
            取消选中的 {cancel.length} 条待发送文字？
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
        )}
        {!person.changed && (
          <>
            <Textarea
              placeholder="写下对方上线后要发送的文字"
              maxLength={4096}
              value={body}
              disabled={busy}
              onChange={(e) => setBody(e.target.value)}
            />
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
          {!person.changed && (
            <Button
              disabled={
                !body.trim() ||
                busy ||
                (editing === null
                  ? items.length >= 32
                  : !waiting.some((i) => i.id === editing))
              }
              onClick={() =>
                void update("enqueue_text", {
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
              {editing !== null ? "保存修改" : "加入待发送"}
            </Button>
          )}
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}
