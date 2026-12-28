import { GroupRoster } from "@/features/groups/GroupRoster";
import { FaceText } from "@/components/shared/FaceText";
import { useQueuedItems } from "@/hooks/useQueuedItems";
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
import { useDrafts } from "@/stores/drafts";
import {
  useRoomPanels,
  ConversationHeader,
  ConversationNotices,
} from "./ConversationHeader";
import { MessageHistory } from "./MessageHistory";
import { ConversationComposer } from "./ConversationComposer";
import { useConversationHistory } from "./useConversationHistory";
import { useMessageActions } from "./useMessageActions";
import { usedQueueSlots } from "@/lib/queueItems";

import { acceptsQueue } from "@/lib/delivery";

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
  const revision = useDrafts((s) => s.moved[contact.key] ?? 0);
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
      <article className="conversation" data-group={!!contact.seat}>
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
                    ? displayName(contact) + " 可能已收到原消息"
                    : "联系人已离线"}
                </DialogDescription>
              </DialogHeader>
              <blockquote className="max-h-[30dvh] overflow-auto rounded-lg bg-muted p-3 whitespace-pre-wrap wrap-anywhere">
                {retry.quote && "> " + retry.quote.excerpt + "\n"}
                <FaceText text={retry.text} />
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
          queuedCount={usedQueueSlots(queue)}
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
