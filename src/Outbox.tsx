import { useState, useEffect, useCallback, useRef } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { Clock3, Trash2 } from "lucide-react";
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
  sending: "正在提交",
  failed: "提交失败，已停止",
  unknown: "上次提交结果未知，请核对聊天记录",
};
type Item = { id: number; body: string; state: keyof typeof statuses };
export function Outbox({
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
  async function update(id?: number) {
    setError("");
    setBusy(true);
    try {
      if (id !== undefined) await invoke("cancel_queued", { key, id });
      else {
        await invoke("enqueue_text", {
          key,
          peer: peerInfo(person),
          text: body,
        });
        setBody("");
      }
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
            保存在本机。uTalk 运行且与「{displayName(person)}
            」重新建立连接后自动发送，重启后仍有效。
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
                  </small>
                </div>
                <Button
                  size="icon"
                  variant="ghost"
                  disabled={busy || item.state === "sending"}
                  aria-label={
                    item.state === "waiting" ? "取消待发送" : "移除记录"
                  }
                  onClick={() => void update(item.id)}
                >
                  <Trash2 />
                </Button>
              </li>
            ))}
          </ul>
        )}
        {!person.online && !person.changed && (
          <Textarea
            placeholder="写下对方上线后要发送的文字"
            maxLength={4096}
            value={body}
            disabled={busy}
            onChange={(e) => setBody(e.target.value)}
          />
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
          {!person.online && !person.changed && (
            <Button
              disabled={!body.trim() || busy || items.length >= 32}
              onClick={() => void update()}
            >
              <Clock3 />
              加入待发送
            </Button>
          )}
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}
