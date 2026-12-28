import { transferApi } from "@/api/transfers";
import { outboxApi } from "@/api/outbox";
import {
  lengthError,
  needsQueue,
  queueEntries,
  sameRecipient,
} from "./delivery";
import { useRef, useState } from "react";
import type { EditorControl } from "../RichText";
import {
  useDrafts,
  plain,
  blocksOf,
  type Media,
  type Block,
  type Draft,
} from "@/stores/drafts";
import { target, mentionsFor, utalkNodes } from "@/features/groups/rooms";
import type { Contact } from "@/types/session";
import {
  useSession,
  canFiles,
  canFolders,
  peerInfo,
  useView,
} from "@/stores/session";

// 会话切换会卸载编辑器，按联系人防止尚未返回的请求重复发送。
const pending = new Set<string>();
function encodeParts(
  parts: Block[],
  contact: Contact,
  individually: boolean,
  automatic: boolean,
) {
  return parts.map((part) => {
    if (part.kind === "text")
      return {
        kind: part.kind,
        text: part.text,
        mentions: contact.seat ? mentionsFor(contact.seat, part.text) : [],
      };
    if (part.kind === "image")
      return { kind: part.kind, data: part.url.split(",")[1] };
    if (individually && !part.picture)
      return { kind: "memberFile" as const, token: part.token, automatic };
    return { kind: part.kind, token: part.token, picture: !!part.picture };
  });
}

function rememberFileMode(
  preference: string,
  remember: boolean,
  individually: boolean,
) {
  try {
    if (remember)
      localStorage.setItem(preference, individually ? "direct" : "card");
    else localStorage.removeItem(preference);
  } catch {
    /* A preference failure must not resubmit the batch. */
  }
}

export function useComposition({
  contact,
  canSend,
  submit,
  sending,
  jump,
  queueSlots,
}: {
  contact: Contact;
  canSend: boolean;
  submit: () => Promise<void>;
  sending: boolean;
  jump: () => void;
  queueSlots?: number;
}) {
  const editor = useRef<EditorControl>(null);
  const key = contact.key;
  const draft = useDrafts((s) => s.entries[key]);
  const parts = blocksOf(draft);
  const media = parts.filter((p): p is Media => p.kind !== "text");
  const hasFolder = media.some((p) => p.kind === "file" && p.items);
  const canWait = queueSlots !== undefined;
  const textOnly = !canWait && (!contact.online || !canFiles(contact));
  const folders =
    canFolders(contact) ||
    (canWait &&
      (!contact.online || !contact.fingerprint || contact.folders !== false));
  const waiting = canWait && needsQueue(contact, media);
  const nativeRoom = !!contact.seat?.native;
  const [revision, reset] = useState(0);
  const [working, lock] = useState(false);
  const busy = working || sending;
  const [error, report] = useState("");
  const [preview, setPreview] = useState<{
    contact: Contact;
    draft?: Draft;
    parts: Block[];
  } | null>(null);
  const confirm = preview?.parts ?? null;
  // 勾选“作为图片”会把原来由文件隔开的两段文字合成一条原生图文。
  const tooLong = confirm
    ? lengthError(contact, confirm, preview?.draft?.reply, waiting)
    : "";
  function review(parts: Block[] | null) {
    setPreview((current) => (current && parts ? { ...current, parts } : null));
  }
  const [individually, setIndividually] = useState(false);
  const preference = "utalk.groupFileMode." + key;
  const [remember, setRemember] = useState(false);
  const [automatic, setAutomatic] = useState(false);
  // Classic's reliable option uses individual plaintext offers. A uTalk
  // member in a mixed room only accepts the group attachment protocol.
  const mixed = useSession((s) => {
    const seat = contact.seat;
    if (!confirm || !seat?.native) return false;
    const nodes = utalkNodes(s.peers);
    return seat.room.members.some(
      (m) => m.joined && m.id !== seat.me && nodes.has(m.id),
    );
  });
  const memberOption =
    nativeRoom &&
    !mixed &&
    confirm?.some((part) => part.kind === "file" && !part.picture);
  function change(list: Block[]) {
    const store = useDrafts.getState();
    store.update(contact, plain(list), store.entries[key]?.reply, list);
    report("");
  }
  function insert(text: string) {
    editor.current?.insert(text);
  }

  async function request() {
    if (!canSend || busy || pending.has(key)) return;
    report("");
    if (!media.length) {
      await submit();
      if (!useDrafts.getState().entries[key]) {
        reset((v) => v + 1);
        requestAnimationFrame(() => editor.current?.focus());
      }
      return;
    }
    if (draft?.reply && !draft.text.trim()) {
      report("引用消息时请填写回复文字");
      return;
    }
    if (
      (hasFolder && !folders) ||
      media.some((m) => textOnly && (m.kind === "image" || !m.items))
    ) {
      report("当前连接不支持草稿中的附件，请移除或等待重新连接");
      return;
    }
    const saved = nativeRoom ? localStorage.getItem(preference) : null;
    setIndividually(saved === "direct");
    setRemember(!!saved);
    setAutomatic(false);
    setPreview({
      contact,
      draft,
      parts: parts.filter((p) => p.kind !== "text" || p.text.trim()),
    });
  }
  async function send() {
    if (!confirm || busy || !canSend || tooLong || pending.has(key)) return;
    const { peers } = useSession.getState();
    const { selected } = useView.getState();
    const current = peers[key];
    if (
      !preview ||
      selected !== key ||
      !sameRecipient(preview.contact, current) ||
      useDrafts.getState().entries[key] !== preview.draft ||
      waiting !== needsQueue(current, media)
    ) {
      review(null);
      report("会话已变化，请重新确认");
      return;
    }
    if (waiting && queueEntries(current, confirm) > queueSlots) {
      report("当前会话最多保留 32 项待发消息");
      return;
    }
    pending.add(key);
    lock(true);
    report("");
    try {
      const outgoing = {
        peer: peerInfo(current),
        key,
        parts: encodeParts(
          confirm,
          current,
          !!memberOption && individually,
          automatic,
        ),
        reply: draft?.reply?.id,
      };
      // 发送路径只选一次。在线请求中断时无法确认对方是否已收到，不能自动再排队。
      if (waiting) {
        await outboxApi.enqueueComposition({ draft: outgoing });
        const store = useDrafts.getState();
        if (store.entries[key] === draft) store.update(contact, "");
        review(null);
        reset((v) => v + 1);
        if (useView.getState().selected === key) jump();
        return;
      }
      const result = await transferApi.sendComposition({
        draft: { ...outgoing, room: current.seat && target(current.seat) },
      });
      if (result.submitted > 0) {
        if (
          memberOption &&
          confirm
            .slice(0, result.submitted)
            .some((p) => p.kind === "file" && !p.picture)
        ) {
          rememberFileMode(preference, remember, individually);
        }
        const left = confirm.slice(result.submitted);
        const store = useDrafts.getState();
        // 部分成功时仅清除已提交的段落，保留尚未发送的回复和新编辑的草稿。
        if (store.entries[key] === draft) {
          const replied = confirm
            .slice(0, result.submitted)
            .some((p) => p.kind === "text");
          store.update(
            contact,
            plain(left),
            replied ? undefined : draft?.reply,
            left,
          );
        }
        review(null);
        reset((v) => v + 1);
        if (useView.getState().selected === key) jump();
      }
      if (result.error)
        report(
          "已提交 " +
            result.submitted +
            " 项，剩余内容仍在草稿中。" +
            result.error,
        );
    } catch (e) {
      report(
        !waiting && !useSession.getState().peers[key]?.online
          ? "连接中断，请核对发送结果后再试。" + String(e)
          : String(e),
      );
    } finally {
      pending.delete(key);
      lock(false);
    }
  }

  return {
    editor,
    draft,
    parts,
    folders,
    textOnly,
    revision,
    busy,
    error,
    confirm,
    change,
    insert,
    request,
    selection: {
      editor,
      contact,
      media,
      busy,
      confirm,
      lock,
      report,
      textOnly,
      folders,
    },
    dialog: {
      waiting,
      contact,
      confirm,
      review,
      report,
      busy,
      canSend: canSend && !tooLong,
      error: tooLong || error,
      media,
      hasFolder,
      memberOption,
      nativeRoom,
      individually,
      setIndividually,
      automatic,
      setAutomatic,
      remember,
      setRemember,
      send,
    },
  };
}

export type Composition = ReturnType<typeof useComposition>;
