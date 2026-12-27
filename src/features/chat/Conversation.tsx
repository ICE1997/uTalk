import { GroupRoster } from "@/features/groups/GroupRoster";
import { useQueuedItems } from "@/features/transfers/TransferActivity";
import { ArrowDown } from "lucide-react";
import { SelectionBar } from "./ChatActions";
import { useState } from "react";
import { Button } from "@/components/ui/button";
import {
  Dialog,
  DialogContent,
  DialogHeader,
  DialogTitle,
  DialogDescription,
  DialogFooter,
} from "@/components/ui/dialog";
import { type Contact, type Message } from "@/types/session";
import { useSession, canText, displayName } from "@/stores/session";
import {
  useRoomPanels,
  ConversationHeader,
  ConversationNotices,
} from "./ConversationHeader";
import { MessageHistory } from "./MessageHistory";
import { ConversationComposer } from "./ConversationComposer";
import { useConversationHistory } from "./useConversationHistory";
import { useMessageActions } from "./useMessageActions";

function acceptsQueue(contact: Contact) {
  return (
    !contact.seat &&
    (contact.key === "local:echo"
      ? !!contact.fingerprint &&
        !contact.native_chat &&
        contact.addr.startsWith("127.")
      : !!contact.fingerprint ||
        (contact.client === "内网通" &&
          /^[a-f0-9]{32}$/i.test(contact.nwt_uid ?? "")))
  );
}

export function Conversation({
  contact,
  onBack,
  onFiles,
  covered,
}: {
  contact: Contact;
  onBack: () => void;
  onFiles: (recovery?: boolean) => void;
  covered: boolean;
}) {
  const [revision, revise] = useState(0);
  const [sending, setSending] = useState(false);
  const [retry, setRetry] = useState<Message | null>(null);
  const mode = useSession((s) => s.mode);
  const busy = useSession((s) => s.busy);
  const { send } = useSession.getState();
  const panels = useRoomPanels();
  const { setPanel, roster, closeRoster } = panels;
  const canQueue = acceptsQueue(contact);
  const [outbox, setOutbox] = useState(false);
  const queue = useQueuedItems(
    canQueue && !outbox && !covered ? contact.key : undefined,
  );
  // Submitted offers already have a live file card in the timeline.
  const pendingMessages = queue.filter(
    (item) => !item.file || item.state !== "sending",
  );
  const lastQueued = pendingMessages.at(-1)?.id;
  const history = useConversationHistory(contact, covered, lastQueued);
  const { atBottom, anchor, jump, search, page } = history;
  const { searching, closeSearch, resetSearch } = search;
  const actions = useMessageActions(
    contact.key,
    resetSearch,
    outbox,
    setOutbox,
  );
  const { checks, setChecks, act } = actions;
  const canRetry =
    !!mode &&
    contact.online &&
    canText(contact) &&
    !contact.changed &&
    !sending &&
    !busy;

  async function resend() {
    if (!canRetry || !retry || retry.transfer || retry.status !== "timeout")
      return;
    setSending(true);
    // 重发使用新包号，不覆盖原回执和输入中的草稿。
    if (
      await send(
        contact.key,
        retry.quote && !retry.quote.target
          ? "> " + retry.quote.excerpt + "\n" + retry.text
          : retry.text,
        retry.quote?.target || undefined,
      )
    ) {
      if (searching) closeSearch();
      jump();
    }
    setRetry(null);
    setSending(false);
  }

  return (
    <div className="timeline-shell">
      <article className="conversation">
        <ConversationHeader
          contact={contact}
          panels={panels}
          actions={actions}
          search={search}
          onBack={onBack}
          onFiles={onFiles}
        />
        <ConversationNotices
          contact={contact}
          panels={panels}
          actions={actions}
          queue={queue}
          canQueue={canQueue}
          covered={covered}
          onFiles={onFiles}
          onRelocated={() => revise((n) => n + 1)}
        />
        <MessageHistory
          contact={contact}
          history={history}
          actions={actions}
          pendingMessages={pendingMessages}
          retry={canRetry ? setRetry : undefined}
        />
        <Dialog
          open={!!retry}
          onOpenChange={(v) => {
            if (!v && !sending) setRetry(null);
          }}
        >
          {retry && (
            <DialogContent className="grid-cols-[minmax(0,1fr)]">
              <DialogHeader>
                <DialogTitle>重新发送消息</DialogTitle>
                <DialogDescription className="wrap-anywhere">
                  {contact.online
                    ? displayName(contact) +
                      " 可能已经收到原消息。确认后会再发送一次。"
                    : "联系人已离线，暂时无法重发。"}
                </DialogDescription>
              </DialogHeader>
              <blockquote className="max-h-[30dvh] overflow-auto rounded-lg bg-muted p-3 whitespace-pre-wrap wrap-anywhere">
                {retry.quote && "> " + retry.quote.excerpt + "\n"}
                {retry.text}
              </blockquote>
              <DialogFooter>
                <Button
                  variant="outline"
                  disabled={sending}
                  onClick={() => setRetry(null)}
                >
                  取消
                </Button>
                <Button disabled={!canRetry} onClick={resend}>
                  确认重发
                </Button>
              </DialogFooter>
            </DialogContent>
          )}
        </Dialog>
        {(!atBottom || !!anchor) && !searching && (
          <Button className="jump" variant="outline" size="sm" onClick={jump}>
            <ArrowDown data-icon="inline-start" />
            {contact.unread ? contact.unread + " 条未读" : "回到最新"}
          </Button>
        )}
        {checks && (
          <SelectionBar
            act={act}
            items={page.messages.filter(
              (m) => !m.recalled && checks.includes(m.id),
            )}
            close={() => setChecks(null)}
          />
        )}
        <ConversationComposer
          contact={contact}
          revision={revision}
          jump={jump}
          queuedCount={queue.length}
          canQueue={canQueue}
          hidden={checks !== null || searching}
          sending={sending}
          setSending={setSending}
          openPanel={() => setPanel(true)}
        />
      </article>
      {roster && contact.seat?.state === "active" && (
        <GroupRoster
          seat={contact.seat}
          close={closeRoster}
          manage={() => setPanel(true)}
        />
      )}
    </div>
  );
}
