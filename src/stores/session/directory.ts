import { messageApi } from "@/api/messages";
import { contactApi } from "@/api/contacts";
import { groupApi } from "@/api/groups";
import { asRoom } from "@/features/groups/rooms";
import type { Seat } from "@/types/rooms";
import type { Contact, DirectoryEntry } from "@/types/session";
import { department } from "@/features/contacts/contactDirectory";
import { useDrafts } from "../drafts";
import { offlineFlags } from "./presence";

export function preferredTab(peers: Record<string, Contact>) {
  return Object.values(peers).some(
    (contact) =>
      !contact.hidden &&
      (contact.last || useDrafts.getState().entries[contact.key]),
  )
    ? ("recent" as const)
    : ("contacts" as const);
}

function mergeDirectory(
  peers: Record<string, Contact>,
  entries: DirectoryEntry[],
) {
  for (const { key, peer, last_seen } of entries) {
    const existing = peers[key];
    if (existing?.online) {
      peers[key] = {
        ...existing,
        remembered: true,
        nick:
          existing.discovery_only && !existing.native_profile
            ? peer.nick
            : existing.nick,
        group:
          existing.native_profile || department(existing)
            ? existing.group
            : peer.group,
      };
    } else {
      peers[key] = {
        ...existing,
        ...peer,
        key,
        remembered: true,
        lastSeen: last_seen,
        ...offlineFlags,
        unread: existing?.unread ?? 0,
      };
    }
  }
}

// 草稿、个人备注、会话历史、内网通名片和群名册按此优先顺序叠加。
export async function loadPeers() {
  const [threads, profiles, directory, rooms] = await Promise.all([
    messageApi.threads(),
    contactApi.profiles(),
    contactApi.directory(),
    groupApi.rooms().catch(() => [] as Seat[]),
  ]);
  const peers: Record<string, Contact> = {};
  for (const [key, draft] of Object.entries(useDrafts.getState().entries)) {
    peers[key] = {
      ...draft.peer,
      key,
      hidden: draft.hidden,
      unread: 0,
      ...offlineFlags,
    };
  }
  for (const { key, peer, ...details } of profiles)
    peers[key] = { ...peer, key, details, unread: 0, ...offlineFlags };
  for (const {
    key,
    peer,
    last,
    unread,
    hidden,
    first_unread,
    mentioned,
  } of threads)
    peers[key] = {
      ...peer,
      key,
      hidden,
      last,
      unread,
      first_unread,
      mentioned,
      ...offlineFlags,
      details: peers[key]?.details,
    };
  mergeDirectory(peers, directory);
  for (const seat of rooms ?? []) {
    const key = "room:" + seat.room.id;
    peers[key] = asRoom(seat, null, peers[key]);
  }
  return peers;
}
