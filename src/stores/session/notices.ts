import { asRoom } from "@/lib/rooms";
import { updateTransfer } from "@/stores/session/messageUpdates";
import type { Contact, Notice } from "@/types/session";
import { useDrafts } from "../drafts";
import { refreshMarks } from "../personal";
import {
  addLog,
  snapshot,
  update,
  type SessionAccess,
  type SessionState,
} from "./access";
import { logPeer, discoveryLabel } from "./capabilities";
import { offlineFlags, onlineContacts } from "./presence";
import { appendMessage, reviseMessage, confirmMessage } from "./updates";
import { receiveShake } from "./shakes";
import { peerStopped, peerTyping } from "../typing";

// 同一批消息可能属于一个会话。即使文件已不是最后一条，仍需让订阅者匹配单条回执。
const observers = new Set<(event: Notice) => void>();
export function watchNotices(cb: (event: Notice) => void) {
  observers.add(cb);
  return () => {
    observers.delete(cb);
  };
}

function connectionDescription(peer: Contact) {
  if (peer.native_chat)
    return (
      "内网通已连接" + (discoveryLabel(peer) && " · " + discoveryLabel(peer))
    );
  if (!peer.discovery_only) return peer.client + " 已上线";
  return peer.native_profile ? "已收到内网通名片" : "已发现内网通设备";
}

function markOffline(
  state: SessionState,
  contact: Contact,
  lastSeen?: number | null,
) {
  const { key } = contact;
  const peers = { ...state.peers };
  if (
    contact.remembered ||
    contact.last ||
    contact.details ||
    useDrafts.getState().entries[key] ||
    state.selected === key
  ) {
    peers[key] = { ...contact, ...offlineFlags, lastSeen };
  } else {
    delete peers[key];
  }
  return {
    peers,
    // A discovery-only record goes away when the device's real endpoint
    // replaces it; logging that as 已下线 next to 已上线 only confuses.
    log: contact.discovery_only
      ? state.log
      : addLog(state.log, logPeer(contact) + "  已下线"),
  };
}

function clearRecalledReply(contact: Contact, id: number) {
  void refreshMarks();
  const drafts = useDrafts.getState();
  const draft = drafts.entries[contact.key];
  if (draft?.reply?.id === id)
    drafts.update(contact, draft.text, undefined, draft.parts);
}

export function acceptNotice(access: SessionAccess, event: Notice) {
  const { get, set, view } = access;
  if (!get().mode) return;
  for (const observer of observers) observer(event);
  if (event.type === "warning") {
    set((s) => ({ error: event.detail, log: addLog(s.log, event.detail) }));
    return;
  }
  if (event.type === "resolved") {
    set((s) => (s.error === event.detail ? { error: "" } : {}));
    return;
  }
  if (event.type === "room") {
    const key = "room:" + event.seat.room.id;
    set((s) => ({
      peers: {
        ...s.peers,
        [key]: asRoom(event.seat, s.mode, s.peers[key], s.network?.prefs),
      },
    }));
    return;
  }

  if (event.type === "online") {
    const { peers, contact, follow } = onlineContacts(
      snapshot(access),
      event.key,
      event.peer,
      useDrafts.getState().entries,
    );
    set((state) => ({
      peers,
      log: addLog(
        state.log,
        logPeer(contact) + "  " + connectionDescription(contact),
      ),
    }));
    if (follow || (get().mode === "local" && !view.get().selected))
      view.get().select(event.key);
    return;
  }
  const { key } = event;
  const current = get().peers[key];
  if (!current) return;
  switch (event.type) {
    case "typing":
      if (current.online && current.native_chat) peerTyping(key);
      return;
    case "offline":
      peerStopped(key);
      return update(access, (state) =>
        markOffline(state, current, event.last_seen),
      );
    case "message":
      if (!event.message.status) peerStopped(key);
      return update(access, (state) =>
        appendMessage(state, current, event.message),
      );
    case "revised":
      if (event.message.recalled) clearRecalledReply(current, event.message.id);
      return update(access, (state) =>
        reviseMessage(state, key, event.message),
      );
    case "transfer":
      return update(access, (state) => updateTransfer(state, key, event.item));
    case "receipt":
      return update(access, (state) =>
        confirmMessage(state, current, event.id, event.delivered),
      );
    case "shake":
      return void receiveShake(access, key);
    case "secret":
      peerStopped(key);
      return set((s) => ({
        secrets: {
          ...s.secrets,
          [key]: [
            ...(s.secrets[key] ?? []),
            { at: event.at, secret: event.text },
          ].slice(-100),
        },
      }));
  }
}
