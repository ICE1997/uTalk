import {
  directDocument,
  mergeMessages,
  updateMessages,
} from "./messageUpdates.ts";
import type { Contact, Message, TransferRecord } from "@/types/session";
import { addLog, type SessionState } from "./access.ts";
import { activeRecord, displayEndpoint } from "./capabilities.ts";

function withTransfer(
  current: TransferRecord[],
  key: string,
  message: Message,
) {
  if (!message.transfer) return current;
  const { id, transfer: item, details, at } = message;
  return [
    { id, key, item, details: details ?? undefined, at },
    ...current,
  ].filter((record, index) => index < 100 || activeRecord(record));
}

export function reviseMessage(
  state: SessionState,
  key: string,
  message: Message,
): Partial<SessionState> {
  let progressByMember = state.progressByMember;
  for (const delivery of message.details?.deliveries ?? []) {
    const uid = delivery.uid;
    if (
      !uid ||
      !progressByMember[uid] ||
      (!message.recalled && delivery.status === "pending")
    )
      continue;
    if (progressByMember === state.progressByMember)
      progressByMember = { ...progressByMember };
    delete progressByMember[uid];
  }
  function refresh(old: Message) {
    if (old.id === message.id) return message;
    if (message.recalled && old.quote?.target === message.id)
      return { ...old, quote: { ...old.quote, target: null } };
    return old;
  }
  const updated: Partial<SessionState> = {
    progressByMember,
    ...updateMessages(state, key, refresh),
  };
  if (message.recalled || message.transfer) {
    const remaining = state.transfers.filter(
      (record) => record.id !== message.id,
    );
    if (message.recalled) {
      updated.lastRecall = message.id;
      updated.transfers = remaining;
    } else {
      updated.transfers = withTransfer(remaining, key, message);
    }
  }
  return updated;
}

export function appendMessage(
  state: SessionState,
  current: Contact,
  message: Message,
): Partial<SessionState> {
  const { key } = current;
  const incoming = message.status === null;
  // 内网通图文会拆成多条记录，连续收到的同一文档只计一次未读。
  const document = directDocument(message);
  const continuing =
    document &&
    current.unread > 0 &&
    current.last?.status === null &&
    document === directDocument(current.last);
  const contact: Contact = {
    ...current,
    last: message,
    hidden: false,
    unread: current.unread + Number(incoming && !continuing),
    first_unread: current.first_unread ?? (incoming ? message.id : null),
    mentioned:
      current.mentioned ||
      !!(
        incoming &&
        current.seat &&
        message.details?.mentions.includes(current.seat.me)
      ),
  };
  const updated: Partial<SessionState> = {
    peers: { ...state.peers, [key]: contact },
    transfers: withTransfer(state.transfers, key, message),
    log: addLog(
      state.log,
      displayEndpoint(current) +
        "  " +
        (incoming ? "收到" : "发出") +
        " #" +
        message.packet,
    ),
  };
  if (
    state.selected === key &&
    !state.anchor &&
    message.text.toLowerCase().includes(state.query.toLowerCase())
  ) {
    updated.page = {
      ...state.page,
      messages: mergeMessages(state.page.messages, [message]),
    };
  }
  return updated;
}

export function confirmMessage(
  state: SessionState,
  contact: Contact,
  id: number,
  delivered: boolean,
): Partial<SessionState> {
  const update = (message: Message): Message =>
    message.id === id
      ? { ...message, status: delivered ? "delivered" : "timeout" }
      : message;
  return {
    ...updateMessages(state, contact.key, update),
    log: addLog(
      state.log,
      displayEndpoint(contact) +
        "  " +
        (delivered ? "已确认" : "超时") +
        " · 记录 " +
        id,
    ),
  };
}
