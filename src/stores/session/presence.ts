// 地址是历史记录的索引，UID 才用于识别经典版设备。两者不能互换。
import type { Contact, Peer, Session, View } from "@/types/session";

export const offlineFlags = {
  online: false,
  native_chat: false,
  native_file_port: null,
} as const;

type Drafts = Readonly<Record<string, unknown>>;

export function onlineContacts(
  state: Pick<Session, "peers"> & Pick<View, "selected">,
  key: string,
  peer: Peer,
  drafts: Drafts,
) {
  const current = state.peers[key];
  const contact: Contact = {
    ...peer,
    key,
    online: true,
    remembered:
      peer.client === "内网通" && !peer.changed && key !== "local:echo",
    unread: current?.unread ?? 0,
    first_unread: current?.first_unread,
    mentioned: current?.mentioned,
    last: current?.last,
    hidden: current?.hidden,
    details: current?.details,
  };
  const peers = { ...state.peers, [key]: contact };
  let follow = false;
  if (!contact.remembered) return { peers, contact, follow };

  for (const old of Object.values(state.peers)) {
    if (old.key === key || !old.remembered) continue;
    if (old.nwt_uid && contact.nwt_uid) {
      if (old.nwt_uid !== contact.nwt_uid) {
        // 同一地址出现不同设备，旧记录只标记下线，不跟随新设备。
        if (old.addr === contact.addr && old.online)
          peers[old.key] = { ...old, ...offlineFlags };
        continue;
      }
    } else if (old.addr !== contact.addr) continue;

    if (old.last || old.details || drafts[old.key]) {
      peers[old.key] = { ...old, remembered: false, ...offlineFlags };
      continue;
    }
    // 仅发现的 9011 占位项可能被 2425 正式联系人替换。
    const placeholder = !old.host && !old.user;
    const sameDevice = !!contact.nwt_uid && contact.nwt_uid === old.nwt_uid;
    if (old.key === state.selected && (placeholder || sameDevice))
      follow = true;
    delete peers[old.key];
  }
  return { peers, contact, follow };
}

export function retainedContacts(peers: Session["peers"], drafts: Drafts) {
  const retained: Session["peers"] = {};
  for (const contact of Object.values(peers)) {
    if (
      contact.seat ||
      contact.remembered ||
      contact.last ||
      contact.details ||
      drafts[contact.key]
    )
      retained[contact.key] = { ...contact, ...offlineFlags };
  }
  return retained;
}
