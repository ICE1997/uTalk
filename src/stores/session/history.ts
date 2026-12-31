import { messageApi } from "@/api/messages";
import type { Session, TimelineMark, View } from "@/types/session";
import { mergeMessages } from "@/stores/session/messageUpdates";
import type { SessionAccess } from "./access";
import { emptyPage, type PageRequests } from "./paging";
import { discardDraft, secretDraft } from "../drafts";

type Actions = Pick<View, "locate" | "select" | "load" | "later">;

/** Address changes (内网通 only) and 振屏; a failure hides the lines only. */
async function relocations(key: string): Promise<TimelineMark[]> {
  const [moves, shakes] = await Promise.all([
    key.startsWith("nwt:")
      ? messageApi.relocations({ key }).catch(() => [])
      : [],
    messageApi.shakes({ key }).catch(() => []),
  ]);
  return [...moves, ...shakes].sort((a, b) => a.at - b.at);
}

/** The open conversation's window: which thread, which page, and where. */
export function historyActions(
  { set: setSession, get: getSession, view: { set, get } }: SessionAccess,
  requests: PageRequests,
): Actions {
  // The stored 振屏 now include those shown live this run.
  const dropLive = (key: string) =>
    setSession((s) =>
      s.shakes[key]?.length ? { shakes: { ...s.shakes, [key]: [] } } : {},
    );
  const fail = (e: unknown) => {
    set({ loading: false });
    setSession({ error: String(e) });
  };
  return {
    async locate(key, id) {
      const current = requests.begin();
      set({ loading: true });
      setSession({ error: "" });
      try {
        const [page, moves] = await Promise.all([
          messageApi.around({ key, id }),
          relocations(key),
        ]);
        if (current()) dropLive(key);
        if (current())
          set((s) => ({
            selected: key,
            query: "",
            page,
            moves,
            anchor: id,
            loading: false,
            unreadJump: s.unreadJump + 1,
          }));
      } catch (e) {
        if (current()) fail(e);
      }
    },
    select(key) {
      if (key === get().selected && key && !get().anchor && !get().query)
        return;
      requests.invalidate();
      // 密聊 messages last until their conversation is left.
      const left = get().selected;
      // 密聊 text typed for the left thread must not go out as a normal
      // message when it is opened again.
      if (left && left !== key && getSession().secretOn[left]) {
        secretDraft(left, false);
        discardDraft(left);
      }
      if (left && left !== key)
        setSession((s) => ({
          ...(s.secrets[left]?.length
            ? { secrets: { ...s.secrets, [left]: [] } }
            : {}),
          ...(s.secretOn[left]
            ? { secretOn: { ...s.secretOn, [left]: false } }
            : {}),
        }));
      set({
        selected: key,
        anchor: 0,
        query: "",
        page: emptyPage,
        moves: [],
        loading: false,
      });
      setSession({ error: "" });
      if (key) void get().load("");
    },
    async load(query, older = false) {
      const key = get().selected;
      if (!key || (older && (get().loading || !get().page.more))) return;
      const current = requests.begin();
      const before = older ? get().page.messages[0]?.id : null;
      set({
        loading: true,
        query,
        ...(!older ? { page: emptyPage, anchor: 0 } : {}),
      });
      try {
        const [data, moves] = await Promise.all([
          messageApi.history({ key, query, before }),
          older ? null : relocations(key),
        ]);
        if (!current() || get().selected !== key) return;
        if (moves) dropLive(key);
        // 查询期间收到的实时消息可能与返回页重叠，保留客户端最新版本。
        set((s) => ({
          loading: false,
          ...(moves ? { moves } : {}),
          page: {
            messages: mergeMessages(data.messages, s.page.messages),
            more: data.more,
          },
        }));
      } catch (e) {
        if (current()) fail(e);
      }
    },
    async later() {
      const { selected: key, page, loading, anchor } = get();
      const after = page.messages.at(-1)?.id;
      if (!key || !anchor || loading || !after) return;
      const current = requests.begin();
      set({ loading: true });
      try {
        const data = await messageApi.after({ key, after });
        if (!current() || get().selected !== key) return;
        set((s) => ({
          loading: false,
          page: {
            ...s.page,
            messages: mergeMessages(s.page.messages, data.messages),
          },
        }));
      } catch (e) {
        if (current()) fail(e);
      }
    },
  };
}

export function readAction({ set }: SessionAccess): Pick<Session, "read"> {
  return {
    async read(key, through) {
      try {
        const changed = await messageApi.read({ key, through });
        if (!changed) return;
        set((s) => {
          const contact = s.peers[key];
          if (!contact?.unread) return s;
          return {
            peers: {
              ...s.peers,
              [key]: {
                ...contact,
                unread: Math.max(0, contact.unread - changed),
                first_unread:
                  changed >= contact.unread ? null : contact.first_unread,
                mentioned: changed < contact.unread && contact.mentioned,
              },
            },
          };
        });
      } catch (e) {
        set({ error: String(e) });
      }
    },
  };
}
