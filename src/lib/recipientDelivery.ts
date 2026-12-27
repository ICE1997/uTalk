import { acceptsQueue } from "@/features/chat/attachments/delivery";
import { canFiles, canText } from "@/stores/session";
import type { Contact } from "@/types/session";

// Reuse the same device rules as the composer. Echo is scoped to its
// own local session and must never be confused with a LAN recipient.
export function destination(person: Contact, files: boolean) {
  if (person.key === "local:echo" || person.changed || !acceptsQueue(person))
    return null;
  return {
    key: person.key,
    wait: !person.online || !canText(person) || (files && !canFiles(person)),
  };
}

export function directCandidate(p: Contact, files: boolean) {
  return (
    !p.seat &&
    !p.changed &&
    ((p.online && canText(p) && (!files || canFiles(p))) ||
      !!destination(p, files))
  );
}

// A moved Classic device and a reused address both require explicit
// reconciliation in the original conversation before scheduling anything.
export function safeCandidates(contacts: Contact[]) {
  const addresses = new Map<string, string>();
  const devices = new Map<string, string>();
  for (const p of contacts) {
    if (!p.online || !p.nwt_uid || p.seat) continue;
    addresses.set(p.addr, p.nwt_uid);
    devices.set(p.nwt_uid, p.addr);
  }
  return contacts.filter((p) => {
    if (p.online || p.seat || !p.nwt_uid || p.fingerprint) return true;
    return (
      (addresses.get(p.addr) ?? p.nwt_uid) === p.nwt_uid &&
      (devices.get(p.nwt_uid) ?? p.addr) === p.addr
    );
  });
}
