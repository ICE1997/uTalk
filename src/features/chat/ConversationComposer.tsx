import { transferApi } from "@/api/transfers";
import { messageApi } from "@/api/messages";
import { outboxApi } from "@/api/outbox";
import { X } from "lucide-react";
import { states, localRoom, waitingForOwner } from "@/features/groups/rooms";
import { useDrafts } from "@/stores/drafts";
import { sameRecipient, needsQueue } from "./attachments/delivery";
import { lazy, Suspense, useMemo, useEffect, useState } from "react";
import { Button } from "@/components/ui/button";
import { type Contact } from "@/types/session";
import { useSession, canText, peerInfo, displayName } from "@/stores/session";

const Composer = lazy(() => import("./Attachments"));
function ReplyImage({ uid }: { uid: string }) {
  const [url, set] = useState("");
  useEffect(() => {
    let live = true;
    set("");
    void transferApi
      .preview({ uid })
      .then((v) => {
        if (live) set(v);
      })
      .catch(() => {});
    return () => {
      live = false;
    };
  }, [uid]);
  return url ? (
    <img className="size-8 rounded object-cover" alt="引用图片" src={url} />
  ) : null;
}

// 切换会话会卸载编辑器。旧请求返回前，同一联系人不能重复提交。
const submitting = new Set<string>();

function useEncodingCheck(checkText: string) {
  const [unsupported, setUnsupported] = useState("");
  useEffect(() => {
    if (!checkText) return;
    let active = true;
    const timer = setTimeout(() => {
      void messageApi
        .canEncode({ text: checkText, charset: "Gbk" })
        .then((ok) => {
          if (active) setUnsupported(ok ? "" : checkText);
        })
        .catch(() => {});
    }, 130);
    return () => {
      active = false;
      clearTimeout(timer);
    };
  }, [checkText]);
  return !!checkText && unsupported === checkText;
}

function OfflinePanel({
  contact,
  hasDraft,
  relocated,
  openPanel,
}: {
  contact: Contact;
  hasDraft: boolean;
  relocated?: Contact;
  openPanel: () => void;
}) {
  const { connect, select } = useSession.getState();
  const mode = useSession((s) => s.mode);
  const busy = useSession((s) => s.busy);
  const local = contact.seat
    ? localRoom(contact.seat)
    : contact.key === "local:echo";
  return (
    <div className="offline-panel">
      <small>
        {contact.seat
          ? contact.seat.state === "active"
            ? waitingForOwner(contact.seat) && mode === "lan"
              ? "等待群主上线并同步成员名单"
              : "当前连接不可用于此群聊"
            : states[contact.seat.state]
          : hasDraft
            ? "联系人已离线，草稿已保留"
            : mode
              ? "联系人已离线"
              : "正在查看本地聊天记录"}
      </small>
      {relocated && (
        <Button
          variant="outline"
          size="sm"
          title="设备标识相同，发送前请核对对方身份"
          onClick={() => select(relocated.key)}
        >
          查看新地址 {relocated.addr.split(":")[0]}
        </Button>
      )}
      {contact.seat && waitingForOwner(contact.seat) && mode === "lan" && (
        <Button size="sm" onClick={openPanel}>
          查看群成员
        </Button>
      )}
      {contact.seat && contact.seat.state === "invited" && (
        <Button size="sm" onClick={openPanel}>
          查看邀请
        </Button>
      )}
      {!mode && (
        <Button
          variant="outline"
          size="sm"
          disabled={busy}
          onClick={() => connect(local ? "local" : "lan")}
        >
          {local ? "本机测试" : "开始发现"}
        </Button>
      )}
    </div>
  );
}

// 输入时只订阅当前会话草稿，消息时间线和标题不需要随按键重新渲染。
export function ConversationComposer({
  contact,
  revision,
  jump,
  queuedCount,
  canQueue,
  hidden,
  sending,
  setSending,
  openPanel,
}: {
  contact: Contact;
  revision: number;
  jump: () => void;
  queuedCount: number;
  canQueue: boolean;
  hidden: boolean;
  sending: boolean;
  setSending: (value: boolean) => void;
  openPanel: () => void;
}) {
  const { send, connect } = useSession.getState();
  const draft = useDrafts((s) => s.entries[contact.key]);
  const draftError = useDrafts((s) => s.error);
  const update = useDrafts((s) => s.update);
  const text = draft?.text || "";
  const reply = draft?.reply;
  const mode = useSession((s) => s.mode);
  const busy = useSession((s) => s.busy);
  const peers = useSession((s) =>
    !contact.online && contact.nwt_uid && !contact.changed
      ? s.peers
      : undefined,
  );
  const relocated = useMemo(
    () =>
      peers &&
      Object.values(peers).find(
        (other) =>
          other.online &&
          !other.changed &&
          other.nwt_uid === contact.nwt_uid &&
          other.addr !== contact.addr,
      ),
    [peers, contact.nwt_uid, contact.addr],
  );
  // 两个不同 UID 共用过同一地址时，旧会话仍可阅读，但不能给新设备提交草稿。
  const replaced =
    peers &&
    !relocated &&
    Object.values(peers).some(
      (other) =>
        other.online &&
        other.addr === contact.addr &&
        other.nwt_uid &&
        other.nwt_uid !== contact.nwt_uid,
    );
  const canWait = canQueue && !contact.changed && !relocated && !replaced;
  const online = contact.online && canText(contact);
  const waiting = !online && canWait;
  const legacy = online && !contact.native_chat && contact.charset === "Gbk";
  const checkText = legacy ? (reply?.excerpt || "") + text : "";
  const incompatible = useEncodingCheck(checkText);
  const queuedDraft =
    waiting || (canWait && draft?.parts && needsQueue(contact, draft.parts));
  const tooLong =
    queuedDraft || contact.native_chat || contact.seat?.native
      ? Array.from(text).length +
          (reply ? Array.from(reply.excerpt).length + 3 : 0) >
        4096
      : draft?.parts?.some(
          (part) => part.kind === "text" && Array.from(part.text).length > 4096,
        );
  const [automatic, setAutomatic] = useState(false);
  useEffect(() => {
    if (!text.trim() || draft?.parts || !contact.online) setAutomatic(false);
  }, [text, draft?.parts, contact.online]);
  useEffect(
    () => setAutomatic(false),
    [contact.key, contact.seat?.room.version],
  );
  const canSend =
    !!(text.trim() || draft?.parts) &&
    !incompatible &&
    !tooLong &&
    (online || waiting) &&
    !(waiting && contact.key === "local:echo" && draft?.parts) &&
    !contact.changed &&
    !sending &&
    !busy;
  async function submit() {
    const { selected, peers } = useSession.getState();
    if (
      !canSend ||
      !draft ||
      draft.parts ||
      submitting.has(contact.key) ||
      useDrafts.getState().entries[contact.key] !== draft ||
      selected !== contact.key ||
      !sameRecipient(contact, peers[contact.key])
    )
      return;
    submitting.add(contact.key);
    setSending(true);
    try {
      if (waiting) {
        const recipient = { key: contact.key, peer: peerInfo(contact) };
        if (reply) {
          await outboxApi.enqueueComposition({
            draft: {
              ...recipient,
              reply: reply.id,
              parts: [{ kind: "text", text, mentions: [] }],
            },
          });
        } else {
          await outboxApi.enqueueText({
            ...recipient,
            text,
            schedule: { id: null, manual: false, ttl: 0 },
          });
        }
      } else if (
        !(await send(contact.key, text, reply?.id, !!contact.seat && automatic))
      ) {
        const current = useSession.getState();
        if (
          canWait &&
          current.selected === contact.key &&
          !current.peers[contact.key]?.online
        ) {
          useSession.setState({
            error: "连接中断，请核对发送结果后再试。" + current.error,
          });
        }
        return;
      }
      setAutomatic(false);
      if (useDrafts.getState().entries[contact.key] === draft)
        update(contact, "");
      if (useSession.getState().selected === contact.key) jump();
    } catch (error) {
      useSession.setState({ error: String(error) });
    } finally {
      submitting.delete(contact.key);
      setSending(false);
    }
  }

  // 搜索或多选期间隐藏编辑器，保留本次的自动补发选择。
  if (hidden) return null;
  if (contact.changed || replaced)
    return (
      <div className="offline-panel" role="alert">
        设备身份有变，已暂停收发。请先核对指纹。
      </div>
    );
  if (contact.online && !online && !waiting)
    return (
      <div className="offline-panel nwt-pending" role="status">
        暂未建立原生文字连接。请检查 UDP 9012 后刷新联系人。
      </div>
    );
  if (!contact.online && !waiting)
    return (
      <OfflinePanel
        contact={contact}
        hasDraft={!!draft}
        relocated={relocated}
        openPanel={openPanel}
      />
    );
  return (
    <Suspense fallback={<footer>正在加载编辑器…</footer>}>
      <Composer
        key={contact.key + ":" + revision}
        contact={contact}
        jump={jump}
        submit={submit}
        sending={sending}
        canSend={canSend}
        queueSlots={
          canWait && contact.key !== "local:echo" ? 32 - queuedCount : undefined
        }
      >
        {waiting && !mode && (
          <section className="flex flex-wrap gap-2 items-center px-1 pb-1 text-xs text-muted-foreground">
            <button
              className="retry-message"
              disabled={busy}
              onClick={() =>
                connect(contact.key === "local:echo" ? "local" : "lan")
              }
            >
              {contact.key === "local:echo" ? "本机测试" : "开始发现"}
            </button>
          </section>
        )}
        {waiting && contact.key === "local:echo" && draft?.parts && (
          <p className="hint">回声助手仅在线时接收附件。</p>
        )}
        {contact.seat && !draft?.parts && !!text.trim() && (
          <label className="flex items-center gap-2 px-1 pb-1 text-xs text-muted-foreground">
            <input
              type="checkbox"
              checked={automatic}
              disabled={sending}
              onChange={(e) => setAutomatic(e.target.checked)}
            />
            仅本条群文字 · 24 小时内自动补发
          </label>
        )}
        {reply && (
          <section className="reply-draft">
            {reply.image && <ReplyImage uid={reply.image} />}
            <p className="truncate">
              <b>
                回复 {reply.mine ? "我" : reply.name || displayName(contact)}
              </b>
              　{reply.excerpt}
            </p>
            <button
              aria-label="取消引用"
              onClick={() => update(contact, text, undefined, draft?.parts)}
            >
              <X className="size-4" />
            </button>
          </section>
        )}
        {reply && online && !contact.replies && (
          <p className="hint">引用将转为普通文字。</p>
        )}
        {tooLong && (
          <p role="status" className="file-error">
            {queuedDraft
              ? "离线文字"
              : contact.native_chat || contact.seat?.native
                ? "原生文字"
                : "每段文字"}
            最多 4096 个字符
            {reply ? "（含引用）" : ""}，请分条发送。
          </p>
        )}
        {incompatible && (
          <p role="status" className="file-error">
            对方使用 GBK，含无法发送的字符。
          </p>
        )}
        {draftError && (
          <p role="status" className="file-error">
            {draftError}
          </p>
        )}
      </Composer>
    </Suspense>
  );
}
