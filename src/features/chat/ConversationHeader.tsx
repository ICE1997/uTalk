import { Pinned, Schedule } from "@/features/history/Reminders";
import { preloadable } from "@/lib/preload";
import {
  RecoveryHint,
  ContactHint,
} from "@/features/transfers/TransferActivity";
import { type Item } from "./QueuedTexts";
import { MoveHint } from "@/features/settings/Relocation";
import { DeviceBadge } from "@/components/shared/DeviceBadge";
import { avatarTone, useAppearance } from "@/stores/appearance";
import {
  UsersRound,
  Pin,
  ArrowLeft,
  Ellipsis,
  BellOff,
  FolderClosed,
  Search,
  X,
} from "lucide-react";
import { RoomPanel } from "@/features/groups/RoomActions";
import { joined, groupType, groupStatus } from "@/features/groups/rooms";
import { Popup, ConfirmAction } from "./ChatActions";
import { ImagePolicy } from "./ImagePolicy";
import { Suspense, useRef, useState } from "react";
import { Button } from "@/components/ui/button";
import { type Contact } from "@/types/session";
import {
  charset,
  displayEndpoint,
  discoveryLabel,
  canText,
  displayName,
} from "@/stores/session";
import { ContactEditor } from "@/features/contacts/ContactEditor";
import { type MessageActions } from "./useMessageActions";
import { type ConversationHistory } from "./useConversationHistory";

export function useRoomPanels() {
  const [panel, setPanel] = useState(false);
  const roster = useAppearance((s) => s.roster);
  const setRoster = useAppearance((s) => s.showRoster);
  const rosterButton = useRef<HTMLButtonElement>(null);
  function closeRoster() {
    setRoster(false);
    rosterButton.current?.focus();
  }
  return { panel, setPanel, roster, setRoster, rosterButton, closeRoster };
}
type Panels = ReturnType<typeof useRoomPanels>;

export function ConversationHeader({
  contact,
  panels,
  actions,
  search,
  onBack,
  onFiles,
}: {
  contact: Contact;
  panels: Panels;
  actions: MessageActions;
  search: ConversationHistory["search"];
  onBack: () => void;
  onFiles: () => void;
}) {
  const { silent, setMenu } = actions;
  const { searching, closeSearch, setSearching } = search;
  const { roster, setRoster, rosterButton, setPanel } = panels;
  return (
    <header data-tauri-drag-region>
      <Button
        variant="ghost"
        size="icon"
        aria-label="返回主页"
        title="返回主页"
        onClick={onBack}
      >
        <ArrowLeft />
      </Button>
      {contact.seat ? (
        // Design: the group's avatar opens its management, as a person's
        // opens the contact card.
        <button
          type="button"
          className="contact-trigger"
          aria-label="群成员与管理"
          title="群成员与管理"
          onClick={() => setPanel(true)}
        >
          <span className="avatar" data-tone={avatarTone(displayName(contact))}>
            {Array.from(displayName(contact))[0]}
            <i data-active={contact.online} />
          </span>
        </button>
      ) : (
        <ContactEditor person={contact}>
          <span className="avatar" data-tone={avatarTone(displayName(contact))}>
            {Array.from(displayName(contact))[0]}
            <i data-active={contact.online && canText(contact)} />
          </span>
        </ContactEditor>
      )}
      <div className="min-w-0 flex-1">
        <h2 className="truncate" title={contact.nick}>
          {displayName(contact)}{" "}
          {silent && (
            <BellOff
              aria-label="消息免打扰"
              className="inline size-4 text-muted-foreground"
            />
          )}
        </h2>
        <div className="peer-security">
          <p
            className="truncate"
            title={
              contact.seat
                ? groupType(contact.seat)
                : displayEndpoint(contact) +
                  (canText(contact) ? " · " + charset(contact) : "")
            }
          >
            <i
              data-active={
                contact.online && !contact.changed && canText(contact)
              }
              data-pending={contact.online && !canText(contact)}
            />
            {contact.seat ? (
              joined(contact.seat).length +
              " 位成员 · " +
              (contact.online
                ? groupType(contact.seat)
                : groupType(contact.seat) + " · " + groupStatus(contact.seat)) +
              (contact.seat.native ? "" : " · 群聊未端到端加密")
            ) : (
              <>
                {contact.online
                  ? contact.native_chat || contact.discovery_only
                    ? ["内网通", discoveryLabel(contact)]
                        .filter(Boolean)
                        .join(" · ")
                    : contact.client
                  : "离线"}{" "}
                ·{" "}
                {contact.key === "local:echo"
                  ? "本机测试"
                  : displayEndpoint(contact).split(":")[0]}
              </>
            )}
          </p>
          {!contact.seat && canText(contact) && (
            <DeviceBadge key={contact.key} person={contact} />
          )}
        </div>
      </div>
      <Button
        size="icon"
        variant="ghost"
        aria-label={searching ? "关闭搜索" : "搜索聊天记录"}
        title={searching ? "关闭搜索" : "搜索聊天记录"}
        onClick={() => (searching ? closeSearch() : setSearching(true))}
      >
        {searching ? <X /> : <Search />}
      </Button>
      {contact.seat?.state === "active" && (
        <Button
          size="icon"
          variant="ghost"
          ref={rosterButton}
          aria-label="切换群成员侧栏"
          title="成员"
          aria-pressed={roster}
          onClick={() => setRoster(!roster)}
        >
          <UsersRound />
        </Button>
      )}
      <Button
        variant="ghost"
        size="icon"
        title="聊天文件"
        aria-label="聊天文件"
        onClick={() => onFiles()}
      >
        <FolderClosed />
      </Button>
      <Button
        size="icon"
        variant="ghost"
        aria-label="会话设置"
        title="会话设置"
        onClick={(e) => {
          const rect = e.currentTarget.getBoundingClientRect();
          setMenu({ x: rect.left, y: rect.bottom });
        }}
      >
        <Ellipsis />
      </Button>
    </header>
  );
}

const Outbox = preloadable(async () => (await import("./Outbox")).default);

export function ConversationNotices({
  contact,
  panels,
  actions,
  queue,
  canQueue,
  covered,
  onFiles,
  onRelocated,
}: {
  contact: Contact;
  panels: Panels;
  actions: MessageActions;
  queue: Item[];
  canQueue: boolean;
  covered: boolean;
  onFiles: (recovery?: boolean) => void;
  onRelocated: () => void;
}) {
  const { panel, setPanel } = panels;
  const {
    reminder,
    schedule,
    outbox,
    setOutbox,
    saved,
    policy,
    setPolicy,
    menu,
    act,
    closeMenu,
    silent,
    prompt,
    setPrompt,
    setChecks,
  } = actions;
  const imageScope = contact.seat?.native
    ? contact.seat.room.id
    : contact.seat
      ? undefined
      : contact.nwt_uid;
  return (
    <>
      <Pinned thread={contact.key} />
      {reminder !== null && (
        <Schedule
          thread={contact.key}
          id={reminder}
          close={() => schedule(null)}
        />
      )}
      {contact.online &&
        !contact.seat &&
        (canQueue && !outbox && !covered ? (
          <ContactHint
            key={contact.key}
            person={contact}
            items={queue}
            open={() => onFiles(true)}
            queue={() => setOutbox(true)}
          />
        ) : (
          <RecoveryHint person={contact} open={() => onFiles(true)} />
        ))}
      {contact.nwt_uid && <MoveHint person={contact} refresh={onRelocated} />}
      {saved && (
        <small className="saved-sticker" role="status">
          {saved}
        </small>
      )}
      {panel && contact.seat && (
        <RoomPanel seat={contact.seat} close={() => setPanel(false)} />
      )}
      {contact.seat?.room.announcement && (
        <button className="room-pin" onClick={() => setPanel(true)}>
          <Pin />
          群公告
          <span className="truncate">{contact.seat.room.announcement}</span>
        </button>
      )}
      {outbox && canQueue && (
        <Suspense fallback={null}>
          <Outbox person={contact} close={() => setOutbox(false)} />
        </Suspense>
      )}
      {policy && imageScope && (
        <ImagePolicy
          thread={contact.key}
          scope={imageScope}
          close={() => setPolicy(false)}
        />
      )}
      {menu && (
        <Popup
          nativeRoom={!!contact.seat?.native}
          // 1:1 chats keep image rules on the contact card.
          images={!!imageScope && !!contact.seat}
          outbox={canQueue && queue.length > 0}
          at={menu}
          act={act}
          close={closeMenu}
          muted={silent}
        />
      )}
      {prompt && (
        <ConfirmAction
          prompt={prompt}
          person={contact}
          close={() => {
            setPrompt(null);
            setChecks(null);
          }}
        />
      )}
    </>
  );
}
