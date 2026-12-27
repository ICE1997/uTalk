import { useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { Clock, FileText, Folder } from "lucide-react";
import { formatSize } from "@/features/transfers/Transfers";
import { Portrait } from "@/features/settings/OwnCard";
import type { Contact } from "@/types/session";
import { canFolders, useSession } from "@/stores/session";

const statuses = {
  waiting: "等待上线",
  changed: "源文件已变更或不可用，请重新选择",
  manual: "等我手动发送",
  expired: "已过期，不会发送",
  sending: "正在提交",
  failed: "提交失败，已停止",
  unknown: "上次提交结果未知，请核对聊天记录",
};
export type Attachment = {
  size: number;
  items?: number | null;
  attempts: number;
};
export type Item = {
  key: string;
  mcp?: boolean;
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
  return p.online ? "等待发送" : statuses.waiting;
}

export function McpOrigin() {
  return (
    <>
      <span>来自 MCP · 本次运行有效</span> ·{" "}
    </>
  );
}

export function FileSize({
  file,
}: {
  file: Pick<Attachment, "items" | "size">;
}) {
  return (
    <span className="whitespace-nowrap">
      {file.items ? file.items + " 项 · " : null}
      {formatSize(file.size)}
    </span>
  );
}

export function QueuedMessage({
  item,
  person,
  open,
}: {
  item: Item;
  person: Contact;
  open: () => void;
}) {
  const [busy, setBusy] = useState(false);
  async function cancel() {
    setBusy(true);
    try {
      await invoke("cancel_queued", { key: person.key, id: item.id });
    } catch (error) {
      useSession.setState({ error: String(error) });
    } finally {
      setBusy(false);
    }
  }
  return (
    <div className="line queued-line" data-mine="true">
      <span aria-hidden="true" className="message-face" data-tone="self">
        <Portrait />
      </span>
      <div className="bubble">
        {item.file ? (
          <div className="flex items-center gap-2">
            {item.file.items ? <Folder size={19} /> : <FileText size={19} />}
            <div className="min-w-0">
              <div>{item.body}</div>
              <span className="text-xs text-muted-foreground">
                <FileSize file={item.file} />
              </span>
            </div>
          </div>
        ) : (
          item.body
        )}
      </div>
      <small className="flex-wrap justify-end">
        <Clock size={14} />
        {item.mcp && <McpOrigin />}
        <span>{describe(person, item)}</span>
        {item.state === "waiting" || item.state === "manual" ? (
          <button
            className="retry-message"
            aria-label={item.file ? "取消待发附件" : "取消待发消息"}
            disabled={busy}
            onClick={cancel}
          >
            取消
          </button>
        ) : (
          item.state !== "sending" && (
            <button className="retry-message" onClick={open}>
              查看
            </button>
          )
        )}
      </small>
    </div>
  );
}
