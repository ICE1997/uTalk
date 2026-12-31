import type { Contact, Peer, Transfer, TransferRecord } from "@/types/session";

const nativeStatuses = {
  available: "在线",
  busy: "忙碌",
  meeting: "开会中",
  away: "离开",
} as const;

/** 只取协议认识的名片字段，备注、草稿和本地会话状态不能随消息发出。 */
export function peerInfo({
  discovery_only,
  native_profile,
  native_info,
  native_chat,
  native_file_port,
  nwt_thread,
  nwt_uid,
  fingerprint,
  changed,
  addr,
  nick,
  user,
  group,
  host,
  client,
  charset,
  clipboard,
  replies,
  folders,
  node,
}: Peer): Peer {
  return {
    discovery_only,
    native_profile,
    native_info,
    native_chat,
    native_file_port,
    nwt_thread,
    nwt_uid,
    fingerprint,
    changed,
    addr,
    nick,
    user,
    group,
    host,
    client,
    charset,
    clipboard,
    replies,
    folders,
    node,
  };
}

export const inProgress = (item: Transfer) =>
  item.stage === "queued" ||
  item.stage === "waiting" ||
  item.stage === "transferring";
export function groupRecipients(record: TransferRecord) {
  return record.item.outgoing && record.key.startsWith("room:")
    ? (record.details?.deliveries.filter(
        (d): d is typeof d & { uid: string } => !!d.uid,
      ) ?? [])
    : [];
}
export function activeRecord(record: TransferRecord) {
  const members = groupRecipients(record);
  return members.length
    ? members.some((d) => d.status === "pending" || d.status === "queued")
    : inProgress(record.item);
}

export const displayName = (peer: Contact) => peer.details?.alias || peer.nick;
// Who a connection-log line is about: the name people know, then the IP.
export function logPeer(peer: Contact) {
  const ip = peer.addr.split(":")[0];
  const name = displayName(peer);
  return name && name !== ip ? name + "  " + ip : ip;
}

// The address used to key history has a logical IPMsg port even when the
// network transport is exclusively Classic. Do not present it as a live port.
/** uTalk devices by name; IPMsg-protocol clients go by 飞鸽, as in settings. */
export function clientName(peer: Contact) {
  if (peer.node) return "uTalk";
  return peer.client === "IPMsg" ? "飞鸽" : peer.client;
}

export function displayEndpoint(peer: Contact) {
  const ip = peer.addr.split(":")[0];
  if (
    peer.native_chat ||
    (peer.online && peer.discovery_only && peer.native_profile)
  )
    return ip + ":9012";
  if (peer.discovery_only) return peer.online ? ip + ":9011" : ip;
  return peer.addr;
}
// discovery_only describes the absence of an IPMsg endpoint. Native text
// is a separate, live capability that never enables files by itself.
export function canText(peer: Peer) {
  return !peer.discovery_only || !!(peer.native_chat && peer.nwt_uid);
}
export function canFiles(peer: Peer) {
  return !peer.discovery_only || !!(peer.native_file_port && peer.nwt_uid);
}
export function canFolders(peer: Contact) {
  if (!peer.online || peer.changed) return false;
  // A uTalk group sends to each member that takes folders and reports the rest.
  if (peer.seat)
    return (
      peer.seat.state === "active" &&
      (!peer.seat.native || !!peer.seat.native.synced)
    );
  return peer.fingerprint
    ? !!peer.folders
    : !!(peer.nwt_uid && peer.native_profile && peer.native_info?.folder_port);
}
/** Whether a folder can go to this contact, now or from the queue: a uTalk
 * that announced folders, or a 内网通 with a device ID. */
export function takesFolders(peer: Contact) {
  if (peer.seat || peer.changed) return false;
  return peer.fingerprint ? !!peer.folders : !!peer.nwt_uid;
}
export function nativeStatus(peer: Contact) {
  const status = peer.native_info?.status;
  return peer.online && peer.native_profile && status
    ? nativeStatuses[status]
    : "";
}
// Full support is the normal case and needs no label; only reduced
// capabilities are named.
export function discoveryLabel(peer: Peer) {
  if (peer.native_file_port && peer.native_chat) return "";
  if (peer.native_chat) return "仅文字";
  return peer.native_profile ? "在线 · 仅名片" : "仅发现";
}

export const charset = (peer: Peer) =>
  peer.native_chat || peer.charset === "Utf8" ? "UTF-8" : "GBK";

/** Devices found on the network right now; groups are not devices. */
export function discoveredPeers(peers: Record<string, Contact>) {
  return Object.values(peers).filter((p) => p.online && !p.seat);
}
