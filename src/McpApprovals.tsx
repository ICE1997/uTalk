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
import { Input } from "@/components/ui/input";
import { future, lastMinute, localMinute } from "./mcpDates";
import {
  DialogDescription,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { pending, type McpDraft, type useMcpDrafts } from "./mcpDrafts";
import { DraftAttachment, DraftDeliveries, ReviewHistory } from "./McpDelivery";
import { useSecurity } from "./privacy";
import "./approvals.css";

type Locate = (key: string, id: number) => void;
type DraftEdit = Pick<McpDraft, "text" | "due_at">;
const labels = {
  pending: "待审批",
  sending: "正在发送",
  sent: "已发出",
  delivered: "已送达",
  accepted: "已加入待办",
  failed: "发送失败",
  partial: "部分失败",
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
  const action = draft.kind === "action";
  return (
    <span className="approval-state" data-status={status}>
      {action && status === "sending"
        ? "正在保存"
        : action && status === "failed"
          ? "保存失败"
          : labels[status]}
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
  edit: (value: DraftEdit) => void;
  now: number;
  locate: Locate;
  back: () => void;
  refresh: () => Promise<void>;
  blocked: boolean;
  busy: boolean;
  setBusy: (busy: boolean) => void;
}) {
  const { text } = draft;
  const isAction = draft.kind === "action";
  const dueAt = draft.due_at ?? null;
  const invalidDue = isAction && dueAt !== null && !future(dueAt, now);
  const limit = isAction ? 200 : 2000;
  const [confirm, review] = useState(false);
  const [error, fail] = useState("");
  const editable = pending(draft, now);
  const count = Array.from(text).length;
  // Match the desktop guard against hidden bidi overrides and control codes.
  const invalidChars =
    (isAction && /[\r\n\t]/u.test(text)) ||
    /[\u0000-\u0008\u000b\u000c\u000e-\u001f\u007f-\u009f\u202a-\u202e\u2066-\u2069\ufffe\uffff]/u.test(
      text,
    );
  const valid =
    count <= limit &&
    (!!draft.attachment || !!text.trim()) &&
    !invalidChars &&
    !invalidDue;
  const disabled = busy || blocked || !valid;
  const quoted = draft.quote !== null;
  async function decide(
    action: "approve" | "reject" | "retry",
    members: string[] = [],
  ) {
    if (
      (action !== "retry" && !pending(draft, Date.now())) ||
      busy ||
      blocked ||
      useSecurity.getState().locked !== false
    )
      return;
    if (action === "approve" && (!confirm || !valid)) return;
    if (
      action === "approve" &&
      isAction &&
      dueAt !== null &&
      !future(dueAt, Date.now())
    )
      return;
    if (
      action === "retry" &&
      (!members.length ||
        members.some(
          (id) =>
            !draft.deliveries?.some((row) => row.id === id && row.retryable),
        ))
    )
      return;
    setBusy(true);
    fail("");
    try {
      if (action === "retry")
        await invoke("mcp_retry", { id: draft.id, members });
      else if (action === "approve")
        await invoke(
          "mcp_approve",
          isAction ? { id: draft.id, text, dueAt } : { id: draft.id, text },
        );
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
        <span>{isAction ? "关联会话" : draft.group ? "群聊" : "单聊"}</span>
        <div>
          <strong>
            <bdi>{draft.name}</bdi>
          </strong>
          {!isAction && draft.group && draft.member_count != null && (
            <span> · 收件人 {draft.member_count} 人</span>
          )}
          {!isAction && (
            <p>
              <bdi>{draft.protocol}</bdi>{" "}
              {draft.address && (
                <>
                  · <bdi>{draft.address}</bdi>
                </>
              )}
            </p>
          )}
        </div>
        <span>来自</span>
        <div>
          <bdi>{draft.client}</bdi> ·{" "}
          {new Date(draft.created_at).toLocaleString("zh-CN", {
            hour12: false,
          })}
        </div>
        {!isAction && !!draft.mentions?.length && (
          <>
            <span>提醒</span>
            <div className="approval-mentions">
              {draft.mentions.map((name, i) => (
                <bdi key={i}>@{name}</bdi>
              ))}
              {editable && <small>发送时将以上提醒加在正文前。</small>}
            </div>
          </>
        )}
      </div>
      {(quoted || draft.source !== null) && (
        <div className="approval-quote">
          <div className="approval-line">
            <strong>{isAction ? "关联消息" : "引用内容"}</strong>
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
      {!isAction && <DraftAttachment draft={draft} editable={editable} />}
      <div className="approval-line">
        {editable && !confirm ? (
          <label htmlFor="draft-text">
            {isAction
              ? "待办标题"
              : draft.attachment
                ? "附件说明（选填）"
                : "草稿正文"}
          </label>
        ) : (
          <strong>
            {isAction
              ? "待办标题"
              : draft.attachment
                ? "附件说明"
                : confirm && editable
                  ? "待发送正文"
                  : "消息正文"}
          </strong>
        )}
        {editable && !confirm && (
          <small className={count > limit ? "text-destructive" : ""}>
            {count} / {limit}
          </small>
        )}
      </div>
      {editable && !confirm ? (
        <textarea
          rows={isAction || draft.attachment ? 2 : 6}
          id="draft-text"
          value={text}
          disabled={busy || blocked}
          onChange={(e) => {
            edit({ text: e.target.value, due_at: dueAt });
            fail("");
          }}
        />
      ) : draft.attachment && !text.trim() ? (
        <small>无附加文字</small>
      ) : (
        <pre className="approval-body">{text}</pre>
      )}
      {invalidChars && editable && (
        <p role="alert" className="file-error">
          {isAction
            ? "请使用单行待办标题，移除换行和控制字符。"
            : "请移除正文中的无效控制字符。"}
        </p>
      )}
      {isAction && (
        <div className="approval-due">
          {editable && !confirm ? (
            <>
              <label htmlFor="draft-due">截止时间（选填）</label>
              <div className="approval-line">
                <Input
                  id="draft-due"
                  type="datetime-local"
                  max={lastMinute}
                  value={localMinute(dueAt)}
                  disabled={busy || blocked}
                  onChange={(e) => {
                    edit({
                      text,
                      due_at: e.target.value
                        ? new Date(e.target.value).getTime()
                        : null,
                    });
                    fail("");
                  }}
                />
                <Button
                  size="sm"
                  variant="outline"
                  disabled={busy || blocked || dueAt === null}
                  onClick={() => {
                    edit({ text, due_at: null });
                    fail("");
                  }}
                >
                  清除时间
                </Button>
              </div>
              <small>确认后加入本机待办，关联会话不会收到消息。</small>
            </>
          ) : (
            <p>
              <strong>截止时间</strong> ·{" "}
              {dueAt === null
                ? "不设截止时间"
                : new Date(dueAt).toLocaleString("zh-CN", { hour12: false })}
            </p>
          )}
          {editable && invalidDue && (
            <p className="file-error" role="alert">
              请选择未来的截止时间，或清除时间。
            </p>
          )}
        </div>
      )}
      {(error || draft.error) && (
        <p role="alert" className="file-error">
          {error || draft.error}
        </p>
      )}
      {editable && confirm && (
        <p className="approval-confirm">
          <ShieldCheck size={17} />
          {isAction ? (
            <span>确认将这项待办保存到本机？不会发送聊天消息。</span>
          ) : (
            <span>
              确认后将
              {draft.attachment ? (
                <>
                  附件「<bdi>{draft.attachment.name}</bdi>」
                </>
              ) : (
                "此消息"
              )}
              发到
              {draft.group ? "群聊" : "单聊"}「<bdi>{draft.name}</bdi>」
              {draft.group && draft.member_count != null
                ? "（收件人 " + draft.member_count + " 人）"
                : ""}
              。
              {draft.group &&
                !!draft.mentions?.length &&
                "群内其他成员也能看到消息。"}
            </span>
          )}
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
                onClick={() => void decide("approve")}
              >
                {isAction ? (
                  <>
                    <ClipboardCheck />
                    确认加入待办
                  </>
                ) : (
                  <>
                    <Send />
                    确认发送
                  </>
                )}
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
                onClick={() => void decide("reject")}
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
                {isAction ? "核对待办" : "核对发送"}
              </Button>
            </>
          )}
        </div>
      )}
      {!editable && !isAction && (
        <DraftDeliveries
          draft={draft}
          disabled={busy || blocked}
          retry={(members) => void decide("retry", members)}
        />
      )}
      <ReviewHistory actions={draft.actions} />
    </div>
  );
}

function matches(d: McpDraft, kind: string, stage: string, now: number) {
  if (kind === "action" && d.kind !== "action") return false;
  if (d.kind === "action" && kind && kind !== "action") return false;
  if (kind === "group" && !d.group) return false;
  if (kind === "direct" && d.group) return false;
  if (kind === "attachment" && !d.attachment) return false;
  if (stage === "pending") return pending(d, now);
  if (stage === "processed") return !pending(d, now);
  if (stage === "failed")
    return d.status === "failed" || d.status === "partial";
  return true;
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
  const [kind, filterType] = useState("");
  const [stage, filterStage] = useState("");
  const [checked, check] = useState<string[]>([]);
  const [rejecting, confirmReject] = useState(false);
  const [batchError, fail] = useState("");
  const [feedback, notify] = useState("");
  // Switching between recipients must never transfer or silently lose an edit.
  // This map lives only until the dialog closes. Confirmation stays per-selection.
  const [edits, setEdits] = useState(() => new Map<string, DraftEdit>());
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
      const edit = edits.get(d.id);
      return edit === undefined ? d : { ...d, ...edit };
    });
  const ordered = [
    ...active,
    ...rows.filter((row) => !pending(row, now)),
  ].filter((d) => matches(d, kind, stage, now));
  // Only explicit selections participate. Newly arrived drafts, hidden rows and
  // stale approvals never join an in-flight bulk decision.
  const batch = ordered.filter(
    (d) => checked.includes(d.id) && pending(d, now),
  );
  const verifying = rejecting && batch.length > 0;
  const visible = verifying ? batch : ordered;
  const selected = visible.find((item) => item.id === chosen);
  function clearSelection() {
    check([]);
    confirmReject(false);
    fail("");
    notify("");
  }
  async function rejectMany() {
    if (!rejecting || busy || error || useSecurity.getState().locked !== false)
      return;
    const ids = batch.filter((d) => pending(d, Date.now())).map((d) => d.id);
    if (!ids.length || ids.length > 32) return;
    setBusy(true);
    try {
      const total = await invoke<number>("mcp_reject_many", { ids });
      clearSelection();
      notify("已拒绝 " + total + " 条草稿。");
    } catch (e) {
      fail(String(e));
      confirmReject(false);
    } finally {
      await refresh();
      setBusy(false);
    }
  }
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
          草稿仅保留到本次应用退出，待审草稿 15
          分钟后过期。发送消息和加入待办都需你确认。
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
          <p>在「设置 → AI 与 MCP」中允许受信任的客户端提交草稿。</p>
        </div>
      ) : (
        <div className="approval-columns" data-selected={!!selected}>
          <div className="approval-index">
            <div className="approval-filters">
              <select
                aria-label="筛选草稿类型"
                value={kind}
                disabled={busy}
                onChange={(e) => {
                  clearSelection();
                  filterType(e.target.value);
                  select(null);
                }}
              >
                <option value="">全部类型</option>
                <option value="direct">单聊</option>
                <option value="group">群聊</option>
                <option value="attachment">附件</option>
                <option value="action">待办</option>
              </select>
              <select
                aria-label="筛选审批状态"
                value={stage}
                disabled={busy}
                onChange={(e) => {
                  clearSelection();
                  filterStage(e.target.value);
                  select(null);
                }}
              >
                <option value="">全部状态</option>
                <option value="pending">待审</option>
                <option value="processed">已处理</option>
                <option value="failed">失败</option>
              </select>
            </div>
            <div className="approval-line">
              <h3>
                {visible.filter((d) => pending(d, now)).length} 条待审 · 共{" "}
                {visible.length} 条
              </h3>
              {batch.length > 0 && !rejecting && (
                <Button
                  variant="destructive"
                  size="sm"
                  disabled={busy || !!error}
                  onClick={() => confirmReject(true)}
                >
                  拒绝所选 · {batch.length}
                </Button>
              )}
            </div>
            {batchError && (
              <p className="file-error" role="alert">
                {batchError}
              </p>
            )}
            {feedback && <p role="status">{feedback}</p>}
            {verifying && (
              <div className="approval-batch">
                <b>拒绝已选的 {batch.length} 条草稿？</b>
                <p>请核对下方的接收方和内容。拒绝后无法恢复。</p>
                <div className="approval-actions">
                  <Button
                    size="sm"
                    variant="destructive"
                    disabled={busy || !!error}
                    onClick={() => void rejectMany()}
                  >
                    确认拒绝
                  </Button>
                  <Button
                    size="sm"
                    variant="outline"
                    disabled={busy}
                    onClick={() => confirmReject(false)}
                  >
                    取消
                  </Button>
                </div>
              </div>
            )}
            <div className="approval-list">
              {!visible.length && <p>没有符合筛选条件的草稿</p>}
              {visible.map((d) => (
                <div className="approval-item" key={d.id}>
                  {pending(d, now) && (
                    <input
                      type="checkbox"
                      aria-label={"选中草稿 " + d.name + " · " + d.client}
                      checked={checked.includes(d.id)}
                      disabled={
                        busy ||
                        verifying ||
                        (batch.length >= 32 && !checked.includes(d.id))
                      }
                      onChange={(e) => {
                        notify("");
                        fail("");
                        confirmReject(false);
                        check(
                          e.target.checked
                            ? [...checked, d.id]
                            : checked.filter((id) => id !== d.id),
                        );
                      }}
                    />
                  )}
                  <button
                    disabled={busy}
                    aria-pressed={d.id === chosen}
                    onClick={() => select(d.id)}
                  >
                    <span className="approval-line">
                      <strong className="truncate">{d.name}</strong>
                      <Status draft={d} now={now} />
                    </span>
                    <span className="truncate">
                      {d.attachment
                        ? "「" +
                          (d.attachment.kind === "image" ? "图片" : "文件") +
                          "」" +
                          d.attachment.name
                        : d.text}
                    </span>
                    <small className="truncate">
                      {d.kind === "action" ? "待办" : d.group ? "群聊" : "单聊"}{" "}
                      · {d.client}
                    </small>
                  </button>
                </div>
              ))}
            </div>
          </div>
          {selected ? (
            <Review
              key={selected.id}
              draft={selected}
              edit={(value) => setEdits(new Map(edits).set(selected.id, value))}
              now={now}
              refresh={refresh}
              blocked={!!error || verifying}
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
