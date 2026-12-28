import {
  useCallback,
  useEffect,
  useLayoutEffect,
  useRef,
  useState,
  type UIEvent,
} from "react";
import { type Contact } from "@/types/session";
import { useSession, useView } from "@/stores/session";

/** 同步滚动、定位和已读边界。翻页期间保留当前视口，避免图片加载后跳回底部。 */
export function useConversationHistory(
  contact: Contact,
  covered: boolean,
  lastQueued: number | undefined,
) {
  const [searching, setSearching] = useState(false);
  const [hit, setHit] = useState<number | null>(null);
  const [filter, setFilter] = useState("");
  const [openingUnread] = useState(() => contact.first_unread);
  const firstUnread = openingUnread ?? contact.first_unread;
  const [atBottom, setBottom] = useState(true);
  const viewport = useRef<HTMLDivElement>(null);
  const oldHeight = useRef<number | null>(null);
  const { read } = useSession.getState();
  const { load } = useView.getState();
  const page = useView((s) => s.page);
  const loading = useView((s) => s.loading);
  const query = useView((s) => s.query);
  const anchor = useView((s) => s.anchor);
  const last = page.messages.at(-1)?.id;
  const lastStage = page.messages.at(-1)?.transfer?.stage;
  const resetSearch = useCallback(() => {
    setHit(null);
    setFilter("");
    setSearching(false);
  }, []);
  function jump() {
    if (anchor) void load("");
    const el = viewport.current;
    if (el) el.scrollTop = el.scrollHeight;
    setBottom(true);
  }
  function stepHit(direction: number) {
    const results = page.messages;
    if (!query || loading || !results.length || filter.trim() !== query) return;
    const current = results.findIndex((m) => m.id === hit);
    const start =
      current < 0
        ? direction > 0
          ? 0
          : results.length - 1
        : (current + results.length + direction) % results.length;
    const id = results[start].id;
    setHit(id);
    viewport.current
      ?.querySelector<HTMLElement>('[data-id="' + id + '"]')
      ?.scrollIntoView({ block: "center" });
  }
  function closeSearch() {
    resetSearch();
    if (query) void load("");
  }
  useEffect(() => {
    if (!searching || filter.trim() === query) return;
    const timer = setTimeout(() => {
      oldHeight.current = null;
      setBottom(true);
      void load(filter.trim());
    }, 200);
    return () => clearTimeout(timer);
  }, [filter, load, query, searching]);
  useLayoutEffect(() => {
    // 定位时一起发布锚点和消息页，继续翻页不能再次滚回原有锚点。
    if (!anchor) return;
    const el = viewport.current?.querySelector<HTMLElement>(
      '[data-id="' + anchor + '"]',
    );
    if (!el) return;
    el.scrollIntoView({ block: "center" });
    el.classList.add("located");
    const timer = setTimeout(() => el.classList.remove("located"), 2600);
    return () => {
      clearTimeout(timer);
      el.classList.remove("located");
    };
  }, [anchor]);
  useLayoutEffect(() => {
    if (loading || (anchor && !oldHeight.current)) return;
    const el = viewport.current;
    if (!el) return;
    if (oldHeight.current !== null) {
      el.scrollTop += el.scrollHeight - oldHeight.current;
      oldHeight.current = null;
    } else if (atBottom) {
      el.scrollTop = el.scrollHeight;
    }
  }, [last, lastStage, lastQueued, loading, atBottom, anchor]);
  useLayoutEffect(() => {
    const el = viewport.current;
    if (!el || !atBottom || anchor || loading || query) return;
    const observer = new ResizeObserver(() => {
      if (oldHeight.current === null) el.scrollTop = el.scrollHeight;
    });
    observer.observe(el);
    const loaded = (e: Event) => {
      if (e.target instanceof HTMLImageElement && oldHeight.current === null)
        el.scrollTop = el.scrollHeight;
    };
    el.addEventListener("load", loaded, true);
    return () => {
      observer.disconnect();
      el.removeEventListener("load", loaded, true);
    };
  }, [atBottom, anchor, loading, query]);
  useEffect(() => {
    if (
      !last ||
      anchor ||
      !contact.unread ||
      covered ||
      loading ||
      searching ||
      !atBottom ||
      last !== contact.last?.id
    )
      return;
    function mark() {
      if (
        last &&
        !document.hidden &&
        document.hasFocus() &&
        !document.querySelector('[role="dialog"]')
      )
        void read(contact.key, last);
    }
    mark();
    window.addEventListener("focus", mark);
    document.addEventListener("visibilitychange", mark);
    // 附件确认和图片预览通过 portal 挂到 body，关闭前不能标记已读。
    const dialogs = new MutationObserver(mark);
    dialogs.observe(document.body, { childList: true });
    return () => {
      dialogs.disconnect();
      window.removeEventListener("focus", mark);
      document.removeEventListener("visibilitychange", mark);
    };
  }, [
    read,
    last,
    contact.key,
    contact.unread,
    anchor,
    contact.last?.id,
    covered,
    searching,
    atBottom,
    loading,
  ]);
  function loadOlder() {
    oldHeight.current = viewport.current?.scrollHeight ?? null;
    void load(query, true);
  }
  function onScroll(e: UIEvent<HTMLDivElement>) {
    const el = e.currentTarget;
    setBottom(el.scrollHeight - el.scrollTop - el.clientHeight < 36);
    if (
      el.scrollTop < 56 &&
      el.scrollHeight > el.clientHeight &&
      !anchor &&
      !loading &&
      page.more &&
      oldHeight.current === null
    ) {
      loadOlder();
    }
  }
  function jumpUnread() {
    if (!firstUnread) return;
    const el = viewport.current?.querySelector<HTMLElement>(
      '[data-id="' + firstUnread + '"]',
    );
    if (el) el.scrollIntoView({ block: "center" });
    else void useView.getState().locate(contact.key, firstUnread);
  }
  return {
    page,
    anchor,
    query,
    last,
    loading,
    firstUnread,
    viewport,
    atBottom,
    jump,
    jumpUnread,
    loadOlder,
    onScroll,
    search: {
      searching,
      setSearching,
      filter,
      setFilter,
      hit,
      setHit,
      stepHit,
      closeSearch,
      resetSearch,
    },
  };
}
export type ConversationHistory = ReturnType<typeof useConversationHistory>;
