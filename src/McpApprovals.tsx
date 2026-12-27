import { useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import {
  ArrowLeft,
  ClipboardCheck,
  Clock3,
  CornerUpLeft,
  RefreshCw,
  Send,
  ShieldCheck,
} from "lucide-react";
import { Button } from "@/components/ui/button";
import {
  DialogDescription,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { pending, type McpDraft, type useMcpDrafts } from "./mcpDrafts";
import { useSecurity } from "./privacy";
import "./approvals.css";

type Locate = (key: string, id: number) => void;
const labels = {
  pending: "待审批",
  sending: "正在发送",
  sent: "已发送",
  delivered: "已送达",
  failed: "发送失败",
  rejected: "已拒绝",
  cancelled: "已取消",
  expired: "已过期",
};
function state(d: McpDraft, now: number) {
  return d.status === "pending" && !pending(d, now) ? "expired" : d.status;
}
function remaining(ms: number) {
  const seconds = Math.max(0, Math.ceil(ms / 1000));
  return Math.floor(seconds / 60) + ":" + String(seconds % 60).padStart(2, "0");
}
function Status({ draft, now }: { draft: McpDraft; now: number }) {
  const status = state(draft, now);
  return (
    <span className="approval-state" data-status={status}>
      {labels[status]}
    </span>
  );
}

function Review({
  draft,
  edit,
  now,
  locate,
  back,
  refresh,
  blocked,
  busy,
  setBusy,
}: {
  draft: McpDraft;
  edit: (text: string) => void;
  now: number;
  locate: Locate;
  back: () => void;
  refresh: () => Promise<void>;
  blocked: boolean;
  busy: boolean;
  setBusy: (busy: boolean) => void;
}) {
  const { text } = draft;
  const [confirm, review] = useState(false);
  const [error, fail] = useState("");
  const editable = pending(draft, now);
  const count = Array.from(text).length;
  // Match the desktop guard against hidden bidi overrides and control codes.
  const invalidChars =
    /[\u0000-\u0008\u000b\u000c\u000e-\u001f\u007f-\u009f\u202a-\u202e\u2066-\u2069\ufffe\uffff]/u.test(
      text,
    );
  const valid = count <= 2000 && !!text.trim() && !invalidChars;
  const disabled = busy || blocked || !valid;
  const quoted = draft.quote !== null;
  async function decide(approve: boolean) {
    if (
      !pending(draft, Date.now()) ||
      busy ||
      blocked ||
      useSecurity.getState().locked !== false
    )
      return;
    if (approve && (!confirm || !valid)) return;
    setBusy(true);
    fail("");
    try {
      if (approve) await invoke("mcp_approve", { id: draft.id, text });
      else await invoke("mcp_reject", { id: draft.id });
    } catch (e) {
      fail(String(e));
    } finally {
      review(false);
      await refresh();
      setBusy(false);
    }
  }
  return (
    <div className="approval-review">
      <div className="approval-line">
        <Button
          className="approval-back"
          variant="ghost"
          size="sm"
          disabled={busy}
          onClick={back}
        >
          <ArrowLeft />
          草稿列表
        </Button>
        <Status draft={draft} now={now} />
        {editable && (
          <span className="approval-clock">
            <Clock3 size={14} />
            {remaining(draft.expires_at - now)} 后过期
          </span>
        )}
      </div>
      <div className="approval-recipient">
        <span>发给</span>
        <div>
          <strong>
            <bdi>{draft.name}</bdi>
          </strong>
          <p>
            <bdi>{draft.protocol}</bdi> · <bdi>{draft.address}</bdi>
          </p>
        </div>
        <span>来自</span>
        <div>
          <bdi>{draft.client}</bdi> ·{" "}
          {new Date(draft.created_at).toLocaleString("zh-CN", {
            hour12: false,
          })}
        </div>
      </div>
      {(quoted || draft.source !== null) && (
        <div className="approval-quote">
          <div className="approval-line">
            <strong>引用内容</strong>
            {draft.source !== null && (
              <Button
                size="sm"
                variant="ghost"
                disabled={busy}
                onClick={() => locate(draft.key, draft.source!)}
              >
                <CornerUpLeft />
                定位原消息
              </Button>
            )}
          </div>
          {quoted && <blockquote>{draft.quote}</blockquote>}
        </div>
      )}
      <div className="approval-line">
        {editable && !confirm ? (
          <label htmlFor="draft-text">草稿正文</label>
        ) : (
          <strong>{confirm && editable ? "待发送正文" : "消息正文"}</strong>
        )}
        {editable && !confirm && (
          <small className={count > 2000 ? "text-destructive" : ""}>
            {count} / 2000
          </small>
        )}
      </div>
      {editable && !confirm ? (
        <textarea
          rows={6}
          id="draft-text"
          value={text}
          disabled={busy}
          onChange={(e) => {
            edit(e.target.value);
            fail("");
          }}
        />
      ) : (
        <pre className="approval-body">{text}</pre>
      )}
      {invalidChars && editable && (
        <p role="alert" className="file-error">
          请移除正文中的无效控制字符。
        </p>
      )}
      {error && (
        <p role="alert" className="file-error">
          {error}
        </p>
      )}
      {editable && confirm && (
        <p className="approval-confirm">
          <ShieldCheck size={17} />
          <span>
            确认后将立即发给「<bdi>{draft.name}</bdi>」。请核对接收方和内容。
          </span>
        </p>
      )}
      {editable && (
        <div className="approval-actions">
          {confirm ? (
            <>
              {/* The send button must not occupy the previous review button's
                  position: a double click must not approve the message. */}
              <Button
                key="confirm"
                disabled={disabled}
                onClick={() => void decide(true)}
              >
                <Send />
                确认发送
              </Button>
              <Button
                variant="outline"
                disabled={busy}
                onClick={() => review(false)}
              >
                继续编辑
              </Button>
            </>
          ) : (
            <>
              <Button
                variant="destructive"
                disabled={busy || blocked}
                onClick={() => void decide(false)}
              >
                拒绝草稿
              </Button>
              <Button
                key="review"
                disabled={disabled}
                onClick={() => {
                  fail("");
                  review(true);
                }}
              >
                核对发送
              </Button>
            </>
          )}
        </div>
      )}
    </div>
  );
}

export default function McpApprovals({
  inbox,
  locate,
  back,
}: {
  inbox: ReturnType<typeof useMcpDrafts>;
  locate: Locate;
  back?: () => void;
}) {
  const { rows, refresh, error, count } = inbox;
  const [now, tick] = useState(Date.now);
  const [busy, setBusy] = useState(false);
  // Switching between recipients must never transfer or silently lose an edit.
  // This map lives only until the dialog closes. Confirmation stays per-selection.
  const [edits, setEdits] = useState(() => new Map<string, string>());
  const [chosen, select] = useState<string | null>(() =>
    window.matchMedia("(max-width:650px)").matches
      ? null
      : (rows.find((d) => pending(d, Date.now()))?.id ?? rows[0]?.id ?? null),
  );
  useEffect(() => {
    tick(Date.now());
    if (!count) return;
    const timer = setInterval(() => tick(Date.now()), 1000);
    return () => clearInterval(timer);
  }, [count]);
  const active = rows
    .filter((d) => pending(d, now))
    .map((d) => {
      const text = edits.get(d.id);
      return text === undefined ? d : { ...d, text };
    });
  const ordered = [...active, ...rows.filter((row) => !pending(row, now))];
  const selected = ordered.find((item) => item.id === chosen);
  return (
    <>
      <DialogHeader>
        <DialogTitle className="flex items-center gap-2">
          {back && (
            <Button
              disabled={busy}
              size="icon-sm"
              variant="ghost"
              aria-label="返回 MCP 设置"
              onClick={back}
            >
              <ArrowLeft />
            </Button>
          )}
          AI 草稿审批
          <Button
            aria-label="刷新草稿"
            variant="ghost"
            size="icon-sm"
            disabled={busy}
            onClick={() => void refresh()}
          >
            <RefreshCw />
          </Button>
        </DialogTitle>
        <DialogDescription>
          仅保留本次运行的草稿。待审草稿 15 分钟后过期，未经你确认不会发送。
        </DialogDescription>
      </DialogHeader>
      {error && (
        <p role="alert" className="file-error">
          {error}
        </p>
      )}
      {!rows.length ? (
        <div className="approval-empty">
          <ClipboardCheck size={32} />
          <strong>暂无 AI 草稿</strong>
          <p>在「设置 → AI 与 MCP」中允许受信任的客户端提交单聊草稿。</p>
        </div>
      ) : (
        <div className="approval-columns" data-selected={!!selected}>
          <div className="approval-list">
            <h3>
              {count} 条待审 · 共 {rows.length} 条
            </h3>
            {ordered.map((d) => (
              <button
                key={d.id}
                disabled={busy}
                aria-pressed={d.id === chosen}
                onClick={() => select(d.id)}
              >
                <span className="approval-line">
                  <strong className="truncate">{d.name}</strong>
                  <Status draft={d} now={now} />
                </span>
                <span className="truncate">{d.text}</span>
                <small className="truncate">{d.client}</small>
              </button>
            ))}
          </div>
          {selected ? (
            <Review
              key={selected.id}
              draft={selected}
              edit={(text) => setEdits(new Map(edits).set(selected.id, text))}
              now={now}
              refresh={refresh}
              blocked={!!error}
              busy={busy}
              setBusy={setBusy}
              locate={locate}
              back={() => select(null)}
            />
          ) : (
            <div className="approval-empty">
              <ClipboardCheck size={30} />
              请从左侧选择一条草稿核对
            </div>
          )}
        </div>
      )}
    </>
  );
}
