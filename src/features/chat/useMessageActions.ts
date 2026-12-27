import { messageApi } from "@/api/messages";
import { transferApi } from "@/api/transfers";
import { usePersonal, mark } from "@/stores/personal";
import { favoriteImage } from "./stickers";
import { useDrafts } from "@/stores/drafts";
import { type MenuAt, type Act, type Prompt } from "./ChatActions";
import { useCallback, useEffect, useState } from "react";
import { isImage } from "@/components/shared/ImagePreview";
import { useSession } from "@/stores/session";

function reportError(error: unknown) {
  useSession.setState({ error: String(error) });
}

// 先写入未读标记，再使用当前会话快照，避免异步返回时覆盖新消息。
async function markUnread(key: string) {
  const id = await messageApi.unread({ key });
  const state = useSession.getState();
  if (state.selected === key) state.select("");
  useSession.setState((s) => {
    const current = s.peers[key];
    return !current
      ? s
      : {
          peers: {
            ...s.peers,
            [key]: {
              ...current,
              unread: Math.max(1, current.unread),
              first_unread: current.first_unread ?? id,
            },
          },
        };
  });
}
export function useMessageActions(
  thread: string,
  resetSearch: () => void,
  outbox: boolean,
  setOutbox: (open: boolean) => void,
) {
  const { manage, load } = useSession.getState();
  const update = useDrafts.getState().update;
  const silent = useSession((s) => s.muted.includes(thread));
  const [saved, setSaved] = useState("");
  useEffect(() => {
    if (!saved) return;
    const id = setTimeout(() => setSaved(""), 2200);
    return () => clearTimeout(id);
  }, [saved]);

  const [policy, setPolicy] = useState(false);
  const [menu, setMenu] = useState<MenuAt | null>(null);
  const closeMenu = useCallback(() => setMenu(null), []);
  const [reminder, schedule] = useState<number | null>(null);
  const [prompt, setPrompt] = useState<Prompt | null>(null);
  const [checks, setChecks] = useState<number[] | null>(null);
  const toggle = useCallback((id: number, range: boolean) => {
    const visible = useSession
      .getState()
      .page.messages.filter((m) => !m.recalled)
      .map((m) => m.id);
    setChecks((old) => {
      if (!old) return null;
      const next = old.filter((n) => visible.includes(n));
      const anchor = next.at(-1);
      if (range && anchor !== undefined) {
        const from = visible.indexOf(anchor),
          to = visible.indexOf(id);
        if (to >= 0) {
          const span = visible.slice(
            Math.min(from, to),
            Math.max(from, to) + 1,
          );
          if (to < from) span.reverse();
          return [...new Set([...next, ...span])].slice(0, 20);
        }
      }
      if (next.includes(id)) return next.filter((n) => n !== id);
      return next.length < 20 ? [...next, id] : next;
    });
  }, []);
  const act = useCallback<Act>(
    (action, items) => {
      setMenu(null);
      const key = thread;
      const person = useSession.getState().peers[key];
      const current = useDrafts.getState().entries[key];
      if (action === "pin") {
        const id = items[0].id;
        const pinned = !usePersonal
          .getState()
          .marks.some((r) => r.id === id && r.pinned);
        void mark(key, id, { kind: "pin", pinned }).catch(reportError);
        return;
      }
      if (action === "remind") {
        schedule(items[0].id);
        return;
      }
      if (action === "outbox") {
        setOutbox(true);
        return;
      }
      if (action === "unread") {
        void markUnread(key).catch(reportError);
        return;
      }
      if (action === "images") {
        setPolicy(true);
        return;
      }
      if (action === "sticker") {
        void favoriteImage(items[0].transfer!.uid)
          .then(() => setSaved("已添加到自定义表情"))
          .catch(reportError);
        return;
      }
      if (action === "select") {
        setChecks([items[0].id]);
        return;
      }
      if (action === "cancel") {
        void transferApi
          .cancel({ uid: items[0].transfer!.uid })
          .catch(reportError);
        return;
      }
      if (action === "copy") {
        void navigator.clipboard
          .writeText(
            items.map((m) => m.transfer?.file.name || m.text).join("\n"),
          )
          .then(() => setSaved("已复制"))
          .catch(reportError);
        setChecks(null);
        return;
      }
      if (action === "reply") {
        const m = items[0];
        update(
          person,
          current?.text || "",
          {
            id: m.id,
            mine: m.status !== null,
            name: m.details?.author.nick,
            image:
              m.transfer &&
              isImage(m.transfer) &&
              m.transfer.stage === "completed"
                ? m.transfer.uid
                : undefined,
            excerpt: Array.from(
              (m.transfer ? m.transfer.file.name : m.text).replace(
                /[\r\n]/g,
                " ",
              ),
            )
              .slice(0, 120)
              .join(""),
          },
          current?.parts,
        );
        resetSearch();
        setChecks(null);
        if (useSession.getState().query || useSession.getState().anchor)
          void load("");
        requestAnimationFrame(() =>
          document
            .querySelector<HTMLElement>('footer [role="textbox"]')
            ?.focus(),
        );
        return;
      }
      if (action === "star") {
        void manage(key, {
          action,
          ids: items.map((m) => m.id),
          value: !items.every((m) => m.starred),
        }).catch(reportError);
        setChecks(null);
        return;
      }
      if (action === "mute") {
        void manage(key, { action, value: !silent }).catch(reportError);
        return;
      }
      setPrompt({ action, items, through: person.last?.id || 0 });
    },
    [thread, manage, silent, load, update, resetSearch, setOutbox],
  );
  return {
    act,
    menu,
    setMenu,
    closeMenu,
    reminder,
    schedule,
    checks,
    setChecks,
    toggle,
    prompt,
    setPrompt,
    policy,
    setPolicy,
    saved,
    outbox,
    setOutbox,
    silent,
  };
}
export type MessageActions = ReturnType<typeof useMessageActions>;
