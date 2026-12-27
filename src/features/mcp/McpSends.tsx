import { useCallback, useEffect, useRef, useState } from "react";
import { invoke, isTauri } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { Button } from "@/components/ui/button";
import { useSecurity } from "@/stores/privacy";

type Send = {
  send_id: string;
  client: string;
  name: string;
  text: string;
  status: string;
  protocol: string;
  created_at: number;
  attachment?: { name: string } | null;
  error?: string | null;
  deliveries?: {
    id: string;
    name: string;
    status: string;
    retryable: boolean;
  }[];
};

const labels: Record<string, string> = {
  sending: "发送中",
  sent: "已发出",
  delivered: "已送达",
  accepted: "已创建",
  partial: "部分成功",
  pending: "待发送",
  queued: "等待对方上线",
  waiting: "等待接收",
  transferring: "传输中",
  failed: "失败",
  rejected: "已拒绝",
  cancelled: "已取消",
  offline: "离线",
  interrupted: "已中断",
  changed: "源文件已变化",
  expired: "已过期",
};

function SendRow({
  row,
  refresh,
}: {
  row: Send;
  refresh: () => Promise<void>;
}) {
  const [selected, select] = useState<string[]>([]);
  const [busy, setBusy] = useState(false);
  const [error, report] = useState("");
  const names = new Map<string, number>();
  const members = (row.deliveries ?? []).map((m) => {
    const order = (names.get(m.name) ?? 0) + 1;
    names.set(m.name, order);
    return { ...m, order };
  });
  const retryable = members.filter((m) => m.retryable);
  const chosen = retryable
    .filter((m) => selected.includes(m.id))
    .map((m) => m.id);
  async function retry() {
    if (busy || !chosen.length || useSecurity.getState().locked !== false)
      return;
    setBusy(true);
    report("");
    try {
      await invoke("mcp_retry_send", { sendId: row.send_id, members: chosen });
      select([]);
    } catch (e) {
      report(String(e));
    } finally {
      await refresh();
      setBusy(false);
    }
  }
  return (
    <details className="border-border border-b py-2 last:border-0">
      <summary className="cursor-pointer">
        <bdi>{row.client}</bdi> → <bdi>{row.name}</bdi> ·{" "}
        <b className={row.error ? "text-destructive" : "text-primary"}>
          {labels[row.status] ?? row.status}
        </b>
        <small className="ml-2">
          {new Date(row.created_at).toLocaleTimeString("zh-CN", {
            hour12: false,
          })}
        </small>
      </summary>
      <div className="grid gap-2 pt-1">
        <small>
          {row.protocol}
          {row.attachment && (
            <>
              {" "}
              · <bdi>{row.attachment.name}</bdi>
            </>
          )}
        </small>
        {row.text && (
          <p className="max-h-24 overflow-auto whitespace-pre-wrap">
            {row.text}
          </p>
        )}
        {row.error && <p className="file-error">{row.error}</p>}
        {members.length > 0 && (
          <div className="mcp-picker">
            {members.map((m) => {
              const name =
                names.get(m.name)! > 1
                  ? m.name + "（同名 " + m.order + "）"
                  : m.name;
              return (
                <label key={m.id}>
                  {m.retryable ? (
                    <input
                      type="checkbox"
                      aria-label={"重试 " + name}
                      checked={selected.includes(m.id)}
                      disabled={busy}
                      onChange={(e) =>
                        select(
                          e.target.checked
                            ? [...selected, m.id]
                            : selected.filter((id) => id !== m.id),
                        )
                      }
                    />
                  ) : (
                    <span />
                  )}
                  <bdi className="col-span-2">{name}</bdi>
                  <small>{labels[m.status] ?? m.status}</small>
                </label>
              );
            })}
          </div>
        )}
        {retryable.length > 0 && (
          <Button
            className="justify-self-end"
            size="sm"
            disabled={busy || !chosen.length}
            onClick={retry}
          >
            {busy ? "重试中…" : "重试所选 " + chosen.length + " 人"}
          </Button>
        )}
        {error && (
          <p role="alert" className="file-error">
            {error}
          </p>
        )}
      </div>
    </details>
  );
}

export default function McpSends() {
  const [rows, update] = useState<Send[]>([]);
  const [error, report] = useState("");
  const generation = useRef(0);
  const active = useRef(false);
  const refresh = useCallback(async () => {
    if (!active.current || useSecurity.getState().locked !== false) return;
    const request = ++generation.current;
    try {
      const items = await invoke<Send[]>("mcp_sends");
      if (
        request === generation.current &&
        useSecurity.getState().locked === false
      ) {
        update(items);
        report("");
      }
    } catch (e) {
      if (request === generation.current) report(String(e));
    }
  }, []);
  useEffect(() => {
    if (!isTauri()) return;
    active.current = true;
    const listener = listen("mcp-sends", refresh);
    void listener.then(refresh).catch((e) => {
      if (active.current) report(String(e));
    });
    window.addEventListener("focus", refresh);
    return () => {
      active.current = false;
      generation.current++;
      window.removeEventListener("focus", refresh);
      void listener.then((stop) => stop()).catch(() => {});
    };
  }, [refresh]);
  if (error)
    return (
      <p role="alert" className="file-error">
        {error}
      </p>
    );
  if (!rows.length) return null;
  return (
    <details className="bg-muted rounded-xl px-3 py-2 text-sm">
      <summary className="cursor-pointer font-medium">
        发送结果 · {rows.length}
      </summary>
      <div className="max-h-[38dvh] overflow-auto overscroll-contain">
        {rows.map((row) => (
          <SendRow key={row.send_id} row={row} refresh={refresh} />
        ))}
      </div>
    </details>
  );
}
