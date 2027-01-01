import { secretApi } from "@/api/secret";
import type { Session } from "@/types/session";
import type { SessionAccess } from "./access";
import { peerInfo } from "./capabilities";
import { discardDraft, secretDraft } from "../drafts";

/**
 * 密聊 lasts while its conversation is open. Leaving it, however that
 * happens, drops the shown messages, the mode and the unsent text, so that
 * text cannot go out as a normal message later. No keys: every conversation.
 */
export function closeSecrets(
  { get, set }: Pick<SessionAccess, "get" | "set">,
  keys?: string[],
) {
  const { secrets, secretOn } = get();
  const open = (
    keys ?? [...Object.keys(secrets), ...Object.keys(secretOn)]
  ).filter((key) => secrets[key]?.length || secretOn[key]);
  if (!open.length) return;
  for (const key of open)
    if (secretOn[key]) {
      secretDraft(key, false);
      discardDraft(key);
    }
  set((s) => {
    const secrets = { ...s.secrets };
    const secretOn = { ...s.secretOn };
    for (const key of open) {
      delete secrets[key];
      delete secretOn[key];
    }
    return { secrets, secretOn };
  });
}

export function secretActions(
  access: SessionAccess,
): Pick<Session, "secretMode" | "sendSecret"> {
  return {
    secretMode(key, on) {
      secretDraft(key, on);
      access.set((s) => ({ secretOn: { ...s.secretOn, [key]: on } }));
    },
    async sendSecret(key, text) {
      const contact = access.get().peers[key];
      if (!contact) throw Error("联系人已离线");
      const at = Date.now();
      const delivered = await secretApi.send({
        key,
        peer: peerInfo(contact),
        text,
      });
      access.set((s) => ({
        secrets: {
          ...s.secrets,
          [key]: [
            ...(s.secrets[key] ?? []),
            { at, secret: text, mine: true, lost: !delivered },
          ].slice(-100),
        },
      }));
    },
  };
}
