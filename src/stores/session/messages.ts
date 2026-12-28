import { messageApi } from "@/api/messages";
import { groupApi } from "@/api/groups";
import { mentionsFor, target } from "@/features/groups/rooms";
import type { Session } from "@/types/session";
import { refreshMarks } from "../personal";
import { useDrafts } from "../drafts";
import type { SessionAccess } from "./access";
import { canText, peerInfo } from "./capabilities";

type Actions = Pick<Session, "manage" | "send">;
export function messageActions({ set, get, view }: SessionAccess): Actions {
  return {
    async manage(key, change) {
      await messageApi.manage({ key, change });
      if (change.action === "delete" || change.action === "clear")
        void refreshMarks();
      if (change.action === "mute") {
        set((s) => ({
          muted: [
            ...s.muted.filter((k) => k !== key),
            ...(change.value ? [key] : []),
          ],
        }));
        return;
      }
      if (change.action === "star") {
        view.set((s) =>
          s.selected === key
            ? {
                page: {
                  ...s.page,
                  messages: s.page.messages.map((m) =>
                    change.ids.includes(m.id)
                      ? { ...m, starred: change.value }
                      : m,
                  ),
                },
              }
            : s,
        );
        return;
      }
      const contact = get().peers[key];
      if (!contact) return;
      const draft = useDrafts.getState().entries[key];
      if (
        change.action === "clear" ||
        (change.action === "delete" &&
          draft?.reply &&
          change.ids.includes(draft.reply.id))
      ) {
        useDrafts
          .getState()
          .update(
            contact,
            change.action === "clear" ? "" : draft?.text || "",
            undefined,
            change.action === "clear" ? undefined : draft?.parts,
          );
      }
      if (change.action === "hide" && draft && !contact.last) {
        useDrafts
          .getState()
          .update(
            { ...contact, hidden: true },
            draft.text,
            draft.reply,
            draft.parts,
          );
      }
      const through =
        change.action === "delete" ? Math.max(...change.ids) : change.through;
      const rows = await messageApi.threads();
      const row = rows.find((t) => t.key === key);
      set((s) => {
        const current = s.peers[key];
        if (!current) return s;
        // 重新获取摘要时可能收到新消息，不能用旧记录回退会话状态。
        const newer =
          (current.last?.id ?? 0) > Math.max(through, row?.last.id ?? 0);
        const peers = newer
          ? s.peers
          : {
              ...s.peers,
              [key]: {
                ...current,
                last: row?.last,
                unread: row?.unread ?? 0,
                first_unread: row?.first_unread,
                mentioned: row?.mentioned,
                hidden: row?.hidden ?? change.action === "hide",
              },
            };
        const transfers = s.transfers.filter(
          (t) =>
            t.key !== key ||
            (change.action === "delete"
              ? !change.ids.includes(t.id)
              : change.action !== "clear" || t.id > through),
        );
        return { peers, transfers };
      });
      const shown = view.get();
      if (shown.selected === key) {
        if (change.action === "hide") shown.select("");
        else await shown.load(shown.query);
      }
    },
    async send(key, text, reply, automatic = false) {
      const contact = get().peers[key];
      if (
        !contact?.online ||
        !canText(contact) ||
        contact.changed ||
        !get().mode
      )
        return false;
      set({ error: "" });
      try {
        if (contact.seat) {
          const seat = contact.seat;
          const mentions = mentionsFor(seat, text);
          await groupApi.post({
            room: target(seat),
            text,
            reply,
            mentions,
            ...(automatic ? { automatic: true } : {}),
          });
        } else if (reply)
          await messageApi.reply({
            key,
            peer: peerInfo(contact),
            id: reply,
            text,
          });
        else
          await messageApi.send({
            peer: peerInfo(contact),
            text,
          });
        return true;
      } catch (e) {
        set({ error: String(e) });
        return false;
      }
    },
  };
}
