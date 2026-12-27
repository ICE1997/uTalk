import { memo } from "react";
import { BellOff, Monitor, Pin, Star, UsersRound } from "lucide-react";
import { avatarTone } from "@/stores/appearance";
import { groupStatus, joined } from "@/features/groups/rooms";
import type { Draft } from "@/stores/drafts";
import type { Contact, Tab } from "@/types/session";
import {
  canText,
  discoveryLabel,
  displayName,
  nativeStatus,
} from "@/stores/session";

const formatTime = new Intl.DateTimeFormat("zh-CN", {
  hour: "2-digit",
  minute: "2-digit",
  hour12: false,
});
const formatDate = new Intl.DateTimeFormat("zh-CN", {
  month: "numeric",
  day: "numeric",
});
function stamp(at: number, today: string) {
  const d = new Date(at);
  return d.toDateString() === today
    ? formatTime.format(d)
    : formatDate.format(d);
}

// Keep selection, click handlers and drag state in the outer button. Only
// this contact's own data changes its avatar, labels and message preview.
export const ContactSummary = memo(function ContactSummary({
  person: p,
  tab,
  draft,
  muted,
  pending,
  reason,
  today,
}: {
  person: Contact;
  tab: Tab;
  draft?: Draft;
  muted: boolean;
  pending: boolean;
  reason?: string;
  today: string;
}) {
  const recent = tab === "recent";
  const name = displayName(p);
  const status = nativeStatus(p);
  const text = canText(p);
  return (
    <>
      <span className="avatar" data-tone={p.seat ? "group" : avatarTone(name)}>
        {p.seat ? (
          <UsersRound className="size-5" />
        ) : p.discovery_only && p.nick === p.addr.split(":")[0] ? (
          <Monitor className="size-5" />
        ) : (
          Array.from(name)[0]
        )}
        <i
          data-presence={
            p.online && p.native_profile ? p.native_info?.status : undefined
          }
          data-active={p.online && text}
          data-pending={!text && p.online}
          aria-label={
            p.online
              ? p.discovery_only || p.native_chat
                ? discoveryLabel(p) || "在线"
                : "在线"
              : "离线"
          }
        />
      </span>
      <span className="min-w-0 flex-1">
        <span className="person-heading">
          <strong className="truncate">{name}</strong>
          {!recent && status && p.native_info?.status !== "available" && (
            <span
              className="native-presence"
              data-presence={p.native_info?.status}
            >
              {status}
            </span>
          )}
          {muted && (
            <BellOff
              className="size-3.5 shrink-0 text-muted-foreground"
              aria-label="消息免打扰"
            />
          )}
          {recent && p.details?.pinned && (
            <Pin className="pin-icon" aria-label="已置顶" />
          )}
          {!recent && p.details?.favorite && (
            <Star className="star-icon" aria-label="已收藏" />
          )}
          {tab === "contacts" && !p.online && !!p.lastSeen && (
            <time
              className="seen-at"
              title={
                "最近在线 · " + new Date(p.lastSeen).toLocaleString("zh-CN")
              }
            >
              {stamp(p.lastSeen, today)}
            </time>
          )}
          {recent && (p.last || draft) && (
            <time>
              {stamp(Math.max(draft?.at ?? 0, p.last?.at ?? 0), today)}
            </time>
          )}
        </span>
        <small className="truncate">
          {(pending || reason === "待发送") && reason && (
            <b className="text-primary">[{reason}] </b>
          )}
          {pending && p.seat?.state === "invited" && (
            <b className="text-primary">[群邀请] </b>
          )}
          {!!p.unread && p.mentioned && (
            <b className="text-primary">[有人 @ 我] </b>
          )}
          {tab === "rooms" && p.seat ? (
            <>
              {p.seat.native ? "内网通 · " : ""}
              {joined(p.seat).length} 人 · {groupStatus(p.seat)}
              {p.seat.room.owner === p.seat.me ? " · 我创建" : ""}
            </>
          ) : recent && draft ? (
            <>
              <b className="text-primary">[草稿] </b>
              {draft.text ||
                (draft.parts || draft.missing ? "待发送附件" : "引用回复")}
            </>
          ) : recent && p.last ? (
            (!p.last.transfer && p.last.status === "timeout"
              ? "[未确认] "
              : p.last.status
                ? "我："
                : p.last.details
                  ? p.last.details.author.nick + "："
                  : "") + p.last.text
          ) : (
            (p.online
              ? p.discovery_only || p.native_chat
                ? discoveryLabel(p) || "内网通"
                : p.client
              : "离线") +
            " · " +
            p.addr.split(":")[0]
          )}
        </small>
      </span>
      {p.unread > 0 && (
        <b className="unread">{p.unread > 99 ? "99+" : p.unread}</b>
      )}
    </>
  );
});
