import { useEffect, useState, type ReactNode } from "react";
import { ArrowRight, FolderUp, Paperclip, Scissors, Files } from "lucide-react";
import RichText from "./RichText";
import { Button } from "@/components/ui/button";
import { MemberPicker } from "@/features/groups/RoomActions";
import { Phrases } from "./Phrases";
import { Emoji } from "./Emoji";
import { ShakeButton } from "./ShakeButton";
import { SecretButton } from "./SecretButton";
import type { Contact } from "@/types/session";
import { canText, displayName, useSession } from "@/stores/session";
import "@/styles/features/outbox.css";
import { useComposition } from "./attachments/useComposition";
import { useAttachmentSelection } from "./attachments/useAttachmentSelection";
import { ComposerFrame } from "./attachments/ComposerFrame";
import { isMac, mod } from "@/lib/platform";

const hotkey = "utalk.sendKey";

export default function Composer({
  contact,
  children,
  canSend,
  submit,
  sending,
  jump,
  queueSlots,
}: {
  contact: Contact;
  children: ReactNode;
  canSend: boolean;
  submit: () => Promise<void>;
  sending: boolean;
  jump: () => void;
  queueSlots?: number;
}) {
  // Same condition as the send path in ConversationComposer.
  const secret = useSession(
    (s) =>
      !!s.secretOn[contact.key] &&
      contact.online &&
      !contact.seat &&
      !!contact.native_info?.hide_record,
  );
  const composition = useComposition({
    contact,
    canSend,
    submit,
    sending,
    jump,
    queueSlots,
  });
  const {
    editor,
    draft,
    parts,
    folders,
    textOnly,
    revision,
    error,
    busy,
    insert,
    change,
    request,
  } = composition;
  const { hover, paste, screenshot, snipping, sticker, choose } =
    useAttachmentSelection(composition.selection);
  const [ctrl, setCtrl] = useState(
    () => localStorage.getItem(hotkey) === "ctrl",
  );
  const [settings, settingsOpen] = useState(false);
  const [shakeError, setShakeError] = useState("");
  useEffect(() => {
    if (!shakeError) return;
    const timer = setTimeout(() => setShakeError(""), 4000);
    return () => clearTimeout(timer);
  }, [shakeError]);
  return (
    <ComposerFrame focus={() => editor.current?.focus()}>
      {hover && (
        <div className="file-drop">
          <Files />
          <strong>松开以添加文件{folders && "或文件夹"}</strong>
          <span>发送给 {displayName(contact)}</span>
        </div>
      )}
      {children}
      {!!draft?.missing && (
        <p className="hint">需重新添加 {draft.missing} 个附件</p>
      )}
      {error && (
        <p className="file-error" role="alert">
          {error}
        </p>
      )}
      {shakeError && (
        <p className="file-error" role="alert">
          {shakeError}
        </p>
      )}
      <RichText
        key={revision}
        ref={editor}
        initial={parts}
        locked={busy}
        seat={contact.seat}
        ctrl={ctrl}
        change={change}
        paste={paste}
        submit={() => void request()}
        placeholder={
          (secret ? "发密聊给 " : "发消息给 ") + displayName(contact)
        }
      />
      <div className="compose-toolbar">
        <div className="file-tools">
          {contact.seat && <MemberPicker seat={contact.seat} insert={insert} />}
          <Phrases insert={insert} disabled={busy} />
          <Emoji
            sticker={textOnly ? undefined : sticker}
            insert={insert}
            legacy={
              contact.online &&
              canText(contact) &&
              !contact.native_chat &&
              contact.charset === "Gbk"
            }
          />
          {!textOnly && (
            <Button
              size="icon"
              variant="ghost"
              title="选择文件"
              aria-label="选择文件"
              disabled={busy}
              onClick={() => choose()}
            >
              <Paperclip />
            </Button>
          )}
          {folders && (
            <Button
              size="icon"
              variant="ghost"
              title="选择文件夹"
              aria-label="选择文件夹"
              disabled={busy}
              onClick={() => choose(undefined, true)}
            >
              <FolderUp />
            </Button>
          )}
          {!textOnly && (
            <Button
              size="icon"
              variant="ghost"
              title="截图"
              aria-label="截图"
              disabled={busy}
              onClick={screenshot}
            >
              <Scissors />
            </Button>
          )}
          {!contact.seat && contact.client === "内网通" && (
            <>
              <SecretButton contact={contact} />
              <ShakeButton contact={contact} fail={setShakeError} />
            </>
          )}
        </div>

        <section className="compose-send">
          {snipping ? (
            <small className="clip-hint" aria-live="polite">
              截图后按 {mod} + V 粘贴
            </small>
          ) : (
            // The hint is also the way to change the send shortcut.
            <button
              type="button"
              className="send-key"
              aria-label="发送快捷键"
              title={ctrl ? "Enter 换行" : "Shift + Enter 换行"}
              aria-expanded={settings}
              onClick={() => settingsOpen(!settings)}
            >
              {ctrl ? (isMac ? "⌘↵ 发送" : "Ctrl + Enter 发送") : "Enter 发送"}
            </button>
          )}
          <Button
            size="icon"
            className="send-button"
            aria-label="发送"
            title="发送"
            disabled={!canSend || busy}
            onClick={request}
          >
            <ArrowRight />
          </Button>
          {settings && (
            <div
              className="send-options"
              // WebKit does not focus a clicked button, so the blur below
              // would close the menu before the click lands.
              onMouseDown={(e) => e.preventDefault()}
              onBlur={(e) => {
                if (!e.currentTarget.contains(e.relatedTarget))
                  settingsOpen(false);
              }}
              onKeyDown={(e) => {
                if (e.key === "Escape") settingsOpen(false);
              }}
            >
              {[false, true].map((v) => (
                <button
                  key={String(v)}
                  autoFocus={ctrl === v}
                  aria-pressed={ctrl === v}
                  onClick={() => {
                    localStorage.setItem(hotkey, v ? "ctrl" : "enter");
                    setCtrl(v);
                    settingsOpen(false);
                    editor.current?.focus();
                  }}
                >
                  {v ? `${mod} + Enter 发送` : "Enter 发送"}
                </button>
              ))}
            </div>
          )}
        </section>
      </div>
    </ComposerFrame>
  );
}
