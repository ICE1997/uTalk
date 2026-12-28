import { TranscriptCard } from "./TranscriptCard";
import { parseTranscript } from "@/lib/transcript";
import { Portrait } from "@/components/shared/OwnCard";
import { avatarTone } from "@/stores/appearance";
import {
  Copy,
  Undo2,
  Forward,
  Reply,
  Ellipsis,
  Star,
  CheckCheck,
  Clock,
  CircleAlert,
} from "lucide-react";
import { DeliveryInfo } from "@/features/groups/RoomActions";
import { mayRecall, type MenuAt, type Act } from "./ChatActions";
import { memo, useMemo, useState } from "react";
import { ImagePreview } from "@/components/shared/ImagePreview";
import { type Message } from "@/types/session";
import { useSession, useView } from "@/stores/session";
import { FileCard } from "@/components/files/FileCard";
import { FaceText } from "@/components/shared/FaceText";
import { soleFace } from "@/lib/faces";

const status = {
  sent: "已发送",
  pending: "待确认",
  delivered: "已送达",
  timeout: "未确认",
};
export const messageTime = new Intl.DateTimeFormat("zh-CN", {
  hour: "2-digit",
  minute: "2-digit",
  hour12: false,
});

function MessageBubble({
  message,
  thread,
  name,
  body,
  query,
  selected,
  act,
}: {
  message: Message;
  thread: string;
  name: string;
  body: string;
  query: string;
  selected: boolean | null;
  act: Act;
}) {
  const [unfolded, unfold] = useState(false);
  const transcript = useMemo(
    () =>
      query || message.transfer || message.recalled || selected !== null
        ? null
        : parseTranscript(body),
    [body, query, message.transfer, message.recalled, selected],
  );
  const preview = useMemo(() => {
    if (query || message.transfer || message.recalled) return body;
    const lines = body.split("\n", 13);
    const start = lines.length > 12 ? lines.slice(0, 12).join("\n") : body;
    return start.length > 600
      ? Array.from(start).slice(0, 600).join("")
      : start;
  }, [body, query, message.transfer, message.recalled]);
  const folded = !unfolded && preview !== body;
  const index = query
    ? message.text.toLowerCase().indexOf(query.toLowerCase())
    : -1;
  const sole = useMemo(() => soleFace(body), [body]);
  return (
    <div
      className="bubble"
      data-face={sole ? true : undefined}
      onDoubleClick={(e) => {
        if (selected === null && !(e.target as Element).closest("button,a")) {
          window.getSelection()?.removeAllRanges();
          act("copy", [message]);
        }
      }}
    >
      {message.quote && (
        <button
          className="quoted"
          disabled={!message.quote.target}
          title={message.quote.target ? "定位原消息" : "本机没有对应的原消息"}
          onClick={() =>
            message.quote?.target &&
            useView.getState().locate(thread, message.quote.target)
          }
        >
          <b>
            {message.quote.mine ? "我" : message.details?.reply?.name || name}
          </b>
          <span>{message.quote.excerpt}</span>
        </button>
      )}
      {transcript ? (
        <TranscriptCard data={transcript} />
      ) : index < 0 ? (
        folded ? (
          <FaceText text={preview + "…"} />
        ) : (
          <FaceText text={body} large={!!sole} />
        )
      ) : (
        <>
          <FaceText text={body.slice(0, index)} />
          <mark>{body.slice(index, index + query.length)}</mark>
          <FaceText text={body.slice(index + query.length)} />
        </>
      )}
      {!transcript && preview !== body && (
        <button
          className="fold-toggle"
          aria-expanded={!folded}
          onClick={() => unfold(!unfolded)}
        >
          {folded ? "展开全文" : "收起全文"}
        </button>
      )}
    </div>
  );
}

function MessageTools({
  message,
  act,
  onMenu,
  nativeRoom,
}: {
  message: Message;
  act: Act;
  onMenu: (menu: MenuAt) => void;
  nativeRoom: boolean;
}) {
  return (
    <span className="line-tools">
      <button
        aria-label="快捷复制"
        title={message.transfer ? "复制文件名" : "复制"}
        onClick={() => act("copy", [message])}
      >
        <Copy />
      </button>
      <button
        aria-label="引用消息"
        title="引用"
        onClick={() => act("reply", [message])}
      >
        <Reply />
      </button>
      {(!message.transfer ||
        (!message.transfer.folder &&
          message.transfer.stage === "completed")) && (
        <button
          aria-label="快捷转发"
          title="转发"
          onClick={() => act("forward", [message])}
        >
          <Forward />
        </button>
      )}
      {mayRecall(message, nativeRoom) && (
        <button
          aria-label="快捷撤回"
          title="撤回"
          onClick={() => act("recall", [message])}
        >
          <Undo2 />
        </button>
      )}
      <button
        aria-label="消息操作"
        title="更多"
        onClick={(e) => {
          const rect = e.currentTarget.getBoundingClientRect();
          onMenu({ x: rect.left, y: rect.bottom, message: message });
        }}
      >
        <Ellipsis />
      </button>
    </span>
  );
}

export const MessageRow = memo(function MessageRow({
  grouped,
  hit,
  gallery,
  selected,
  onMenu,
  act,
  onToggle,
  name,
  thread,
  message,
  query,
  retry,
}: {
  hit: boolean;
  grouped: boolean;
  gallery: boolean;
  selected: boolean | null;
  onMenu: (menu: MenuAt) => void;
  act: Act;
  onToggle: (id: number, range: boolean) => void;
  name: string;
  thread: string;
  message: Message;
  query: string;
  retry?: (message: Message) => void;
}) {
  const latest = useSession((s) =>
    message.transfer
      ? s.transfers.find((r) => r.item.uid === message.transfer?.uid)?.item
      : null,
  );
  const seat = useSession((s) => s.peers[thread]?.seat);
  const me = seat?.me;
  const sender = message.status ? "我" : message.details?.author.nick || name;
  const [expanded, setExpanded] = useState(false);
  const body =
    expanded && message.original_text ? message.original_text : message.text;
  const Status =
    message.status === "timeout"
      ? CircleAlert
      : message.status === "pending"
        ? Clock
        : CheckCheck;
  return (
    <div
      className="line"
      data-match={hit}
      data-grouped={grouped}
      data-mine={message.status !== null}
      data-id={message.id}
      data-checked={!!selected}
      onContextMenu={(e) => {
        e.preventDefault();
        if (selected === null)
          onMenu({ x: e.clientX, y: e.clientY, message: message });
      }}
      onClickCapture={(e) => {
        if (selected !== null) {
          e.preventDefault();
          e.stopPropagation();
          if (!message.recalled) onToggle(message.id, e.shiftKey);
        }
      }}
    >
      {!grouped && !message.recalled && !gallery && (
        <span
          aria-hidden="true"
          className="message-face"
          data-tone={message.status ? "self" : avatarTone(sender)}
        >
          {message.status ? <Portrait /> : Array.from(sender)[0]}
        </span>
      )}
      {selected !== null && !message.recalled && (
        <button
          role="checkbox"
          aria-label={"选择消息 " + message.id}
          aria-checked={selected}
          className="choice-dot"
        >
          {selected ? "✓" : ""}
        </button>
      )}
      {message.details &&
        !message.status &&
        (!grouped || (me && message.details.mentions.includes(me))) && (
          <div className="group-author">
            {message.details.author.nick}
            {me && message.details.mentions.includes(me) && <b>@我</b>}
          </div>
        )}
      {message.recalled ? (
        <span className="recalled">消息已撤回</span>
      ) : message.transfer ? (
        gallery ? (
          <ImagePreview item={latest ?? message.transfer} />
        ) : (
          <FileCard thread={thread} item={latest ?? message.transfer} />
        )
      ) : (
        <MessageBubble
          message={message}
          thread={thread}
          name={name}
          body={body}
          query={query}
          selected={selected}
          act={act}
        />
      )}
      <small
        data-status={message.transfer ? null : message.status}
        title={new Date(message.at).toLocaleString()}
      >
        {message.starred && <Star className="gold" aria-label="已收藏" />}
        {(!grouped || message.status || message.starred) && (
          <time>{messageTime.format(message.at)}</time>
        )}
        {message.original_text && !message.recalled && selected === null && (
          <button
            type="button"
            className="original-toggle"
            aria-expanded={expanded}
            title={expanded ? "收起推广后缀" : "已隐藏推广后缀"}
            onClick={() => setExpanded((value) => !value)}
          >
            {expanded ? "收起原文" : "查看原文"}
          </button>
        )}
        {selected === null && !message.recalled && (
          <MessageTools
            message={message}
            act={act}
            onMenu={onMenu}
            nativeRoom={!!seat?.native}
          />
        )}
        {!message.recalled && message.status && message.details && (
          <DeliveryInfo m={message} thread={thread} />
        )}
        {!message.recalled &&
          !message.details &&
          message.status &&
          !message.transfer && (
            <>
              <Status />
              {status[message.status as keyof typeof status]}
              {message.status === "timeout" && (
                <button
                  className="retry-message"
                  disabled={!retry}
                  title={retry ? "重发" : "对方在线后可重发"}
                  onClick={() => retry?.(message)}
                >
                  重发
                </button>
              )}
            </>
          )}
      </small>
    </div>
  );
});
