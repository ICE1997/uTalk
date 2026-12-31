import { secretApi } from "@/api/secret";
import type { Session } from "@/types/session";
import type { SessionAccess } from "./access";
import { peerInfo } from "./capabilities";
import { secretDraft } from "../drafts";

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
