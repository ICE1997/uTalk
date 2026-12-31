import { transferApi } from "@/api/transfers";
import { preloadable } from "@/lib/preload";
import { messageApi } from "@/api/messages";
import { outboxApi } from "@/api/outbox";
import { X } from "lucide-react";
import { states, localRoom, waitingForOwner } from "@/lib/rooms";
import { blocksOf, useDrafts } from "@/stores/drafts";
import { localTyping } from "@/stores/typing";
import { lengthError, sameRecipient, needsQueue } from "@/lib/delivery";
import { Suspense, useMemo, useEffect, useRef, useState } from "react";
import { Button } from "@/components/ui/button";
import { type Contact } from "@/types/session";
import {
  useSession,
  canText,
  peerInfo,
  displayName,
  useView,
} from "@/stores/session";

const Composer = preloadable(
  async () => (await import("./Attachments")).default,
);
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
  relocated,
  openPanel,
}: {
  contact: Contact;
  relocated?: Contact;
  openPanel: () => void;
}) {
  const { connect } = useSession.getState();
  const { select } = useView.getState();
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
          : relocated
            ? "对方已换到新地址"
            : mode
              ? "联系人已离线"
              : "未连接"}
      </small>
      {relocated && (
        <Button
          variant="outline"
          size="sm"
          title="发送前核对对方身份"
          onClick={() => select(relocated.key)}
        >
          去 {relocated.addr.split(":")[0]} 发送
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
  // Only edits count: opening a conversation with a saved draft is not typing.
  const typed = useRef({ key: contact.key, text });
  useEffect(() => {
    const last = typed.current;
    typed.current = { key: contact.key, text };
    if (last.key === contact.key && last.text !== text && text && online)
      localTyping(contact);
  }, [contact, text, online]);
  const waiting = !online && canWait;
  const secretOn = useSession((s) => !!s.secretOn[contact.key]);
  const secret =
    secretOn && online && !contact.seat && !!contact.native_info?.hide_record;
  const secretError =
    secret && (draft?.parts || reply) ? "密聊只发文字，不能引用" : "";
  const legacy = online && !contact.native_chat && contact.charset === "Gbk";
  const checkText = legacy ? (reply?.excerpt || "") + text : "";
  const incompatible = useEncodingCheck(checkText);
  const queuedDraft =
    waiting || !!(canWait && draft?.parts && needsQueue(contact, draft.parts));
  const tooLong = lengthError(contact, blocksOf(draft), reply, queuedDraft);
  const canSend =
    !!(text.trim() || draft?.parts) &&
    !incompatible &&
    !tooLong &&
    !secretError &&
    (online || waiting) &&
    !(waiting && contact.key === "local:echo" && draft?.parts) &&
    !contact.changed &&
    !sending &&
    !busy;
  async function submit() {
    const { peers } = useSession.getState();
    const { selected } = useView.getState();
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
      if (secret) {
        await useSession.getState().sendSecret(contact.key, text);
      } else if (waiting) {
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
      } else if (!(await send(contact.key, text, reply?.id, !!contact.seat))) {
        const current = useSession.getState();
        if (
          canWait &&
          useView.getState().selected === contact.key &&
          !current.peers[contact.key]?.online
        ) {
          useSession.setState({
            error: "连接中断，核对发送结果后再试。" + current.error,
          });
        }
        return;
      }
      if (useDrafts.getState().entries[contact.key] === draft)
        update(contact, "");
      if (useView.getState().selected === contact.key) jump();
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
        设备身份有变，核对指纹后才能收发
      </div>
    );
  if (contact.online && !online && !waiting)
    return (
      <div className="offline-panel nwt-pending" role="status">
        文字连接未建立，检查 UDP 9012 后刷新联系人
      </div>
    );
  if (!contact.online && !waiting)
    return (
      <OfflinePanel
        contact={contact}
        relocated={relocated}
        openPanel={openPanel}
      />
    );
  return (
    <Suspense fallback={<footer>加载中…</footer>}>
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
          <p className="hint">回声助手仅在线时接收附件</p>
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
          <p className="hint">对方不支持引用，将转为文字</p>
        )}
        {secret && (
          <section className="reply-draft secret-draft">
            <p>密聊中，双方都不保存</p>
            <button
              aria-label="关闭密聊"
              onClick={() =>
                useSession.getState().secretMode(contact.key, false)
              }
            >
              <X className="size-4" />
            </button>
          </section>
        )}
        {secretError && (
          <p role="status" className="file-error">
            {secretError}
          </p>
        )}
        {tooLong && (
          <p role="status" className="file-error">
            {tooLong}
          </p>
        )}
        {incompatible && (
          <p role="status" className="file-error">
            含 GBK 无法发送的字符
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
