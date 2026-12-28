import { messageApi } from "@/api/messages";
import { ForwardDialog } from "./ForwardDialog";
import { useState } from "react";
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
import type { Contact, Message } from "@/types/session";
import { displayName, useSession } from "@/stores/session";

import type { Prompt } from "./ChatActions";

const titles = {
  recall: "撤回消息",
  delete: "删除消息",
  clear: "清空聊天记录",
  hide: "移除会话",
  export: "导出聊天记录",
};
const localDate = (date: string, next = false) => {
  const d = new Date(date + "T00:00:00");
  if (next) d.setDate(d.getDate() + 1);
  return d.getTime();
};
function describe(m: Message) {
  const file = m.transfer;
  return file ? file.path?.split(/[\\/]/).pop() || file.file.name : m.text;
}

export function ConfirmAction({
  prompt,
  person,
  close,
}: {
  prompt: Prompt;
  person: Contact;
  close: () => void;
}) {
  const { action, items, through } = prompt;
  const manage = useSession((s) => s.manage);
  const [start, setStart] = useState("");
  const [end, setEnd] = useState("");
  const [html, setHtml] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const [result, setResult] = useState("");
  const name = displayName(person);
  const dangerous = action === "clear" || action === "delete";
  if (action === "forward")
    return <ForwardDialog person={person} items={items} close={close} />;
  async function confirm() {
    if (action === "forward") return;
    setBusy(true);
    setError("");
    try {
      if (action === "recall") {
        await messageApi.recall({ key: person.key, id: items[0].id });
        close();
        return;
      }
      if (action === "export") {
        const from = start ? localDate(start) : 0,
          until = end ? localDate(end, true) : 8640000000000000;
        if (!(until > from)) throw Error("结束日期不能早于开始日期");
        const output = await messageApi.exportChat({
          options: {
            key: person.key,
            name,
            from,
            until,
            through,
            html,
            offset: -new Date().getTimezoneOffset(),
          },
        });
        if (output)
          setResult("已导出 " + output.count + " 条消息到 " + output.path);
        return;
      }
      if (action === "delete")
        await manage(person.key, { action, ids: items.map((m) => m.id) });
      else await manage(person.key, { action, through });
      close();
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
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
          <DialogTitle>{titles[action]}</DialogTitle>
          <DialogDescription className="wrap-anywhere">
            {action === "recall"
              ? items[0]?.document_id && !items[0]?.details
                ? "这条单聊消息中的文字和图片将一起撤回。对方已保存的副本仍会保留。"
                : items[0]?.details?.document
                  ? "这段文字和图片属于同一条群图文，将一起撤回。已保存的文件和离线副本仍会保留。"
                  : items[0]?.transfer
                    ? "将停止本次分享并向在线群成员发送撤回请求。对方已保存的文件和离线副本仍会保留。" +
                      (items[0].details?.deliveries.some((d) => d.individual)
                        ? "单聊补发的邀请无法撤回。"
                        : "")
                    : "将向在线设备发送撤回请求。对方可能已保存副本，离线设备和引用摘要不受影响。部分客户端无法确认撤回结果。"
              : action === "clear"
                ? "清空与 " +
                  name +
                  " 的本地消息、收藏、提醒、置顶、文件记录和草稿。此操作无法撤销，磁盘文件和对方记录将保留。"
                : action === "delete"
                  ? "删除所选 " +
                    items.length +
                    " 条本地消息及其收藏、提醒和置顶，保留磁盘文件和对方记录。此操作无法撤销。"
                  : action === "hide"
                    ? "从会话列表移除 " +
                      name +
                      " 并将当前消息标记为已读。历史记录和草稿保留，新消息会让会话重新出现。"
                    : "导出与 " +
                      name +
                      " 的本地消息。日期留空表示不限，附件仅记录名称，请妥善保管明文文件。"}
          </DialogDescription>
        </DialogHeader>
        {result ? (
          <div role="status" className="wrap-anywhere rounded-lg bg-muted p-3">
            {result}
          </div>
        ) : (
          <>
            {action === "delete" && (
              <div className="message-review">
                {items.map((m) => (
                  <p key={m.id}>{describe(m)}</p>
                ))}
              </div>
            )}
            {action === "export" && (
              <>
                <div className="export-range">
                  <label>
                    开始日期
                    <Input
                      type="date"
                      value={start}
                      onChange={(e) => setStart(e.target.value)}
                    />
                  </label>
                  <label>
                    结束日期
                    <Input
                      type="date"
                      value={end}
                      onChange={(e) => setEnd(e.target.value)}
                    />
                  </label>
                </div>
                <div className="flex gap-2">
                  {["TXT 纯文本", "HTML 网页"].map((s, i) => (
                    <Button
                      key={s}
                      variant={html === !!i ? "default" : "outline"}
                      aria-pressed={html === !!i}
                      onClick={() => setHtml(!!i)}
                    >
                      {s}
                    </Button>
                  ))}
                </div>
              </>
            )}
          </>
        )}
        {error && (
          <p role="alert" className="file-error">
            {error}
          </p>
        )}
        <DialogFooter>
          <Button variant="outline" disabled={busy} onClick={close}>
            {result ? "完成" : "取消"}
          </Button>
          {!result && (
            <Button
              disabled={busy}
              variant={dangerous ? "destructive" : "default"}
              onClick={confirm}
            >
              {busy
                ? "处理中…"
                : action === "recall"
                  ? "确认撤回"
                  : action === "export"
                    ? "选择保存位置"
                    : action === "hide"
                      ? "确认移除"
                      : action === "clear"
                        ? "确认清空"
                        : "确认删除"}
            </Button>
          )}
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}
