import { messageApi, type SearchHit } from "@/api/messages";
import { flattenFaces } from "@/lib/faces";
import { useEffect, useMemo, useRef, useState } from "react";
import { isTauri } from "@tauri-apps/api/core";
import {
  Search,
  Star,
  MessageSquare,
  FileText,
  Folder,
  ImageIcon,
  ChevronRight,
  UserRound,
} from "lucide-react";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { DialogTitle } from "@/components/ui/dialog";
import type { Message } from "@/types/session";
import { displayName, displayEndpoint, useSession } from "@/stores/session";
import { isImage } from "@/components/shared/ImagePreview";
import { useContactSearch } from "@/lib/contactSearch";

const kinds = {
  all: "全部",
  contacts: "联系人",
  text: "消息",
  files: "文件与图片",
};
type Kind = keyof typeof kinds;
const date = new Intl.DateTimeFormat("zh-CN", {
  month: "short",
  day: "numeric",
  hour: "2-digit",
  minute: "2-digit",
});

function Results({
  query,
  kind,
  starred,
  open,
}: {
  query: string;
  kind: Kind;
  starred: boolean;
  open: (key: string, id?: number) => void;
}) {
  const peers = useSession((s) => s.peers);
  const manage = useSession((s) => s.manage);
  const [hits, setHits] = useState<SearchHit[]>([]);
  // Where the next page starts; null when nothing older remains.
  const [more, setMore] = useState<number | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  // The query the shown hits belong to. Old hits stay up while the next
  // search runs, so typing doesn't flash "no results" between keystrokes.
  const [shown, setShown] = useState<string | null>(null);
  const seq = useRef(0);
  const contactQuery =
    !starred && (kind === "all" || kind === "contacts") ? query : "";
  const match = useContactSearch(contactQuery);
  const contacts = useMemo(
    () => (contactQuery ? match(Object.values(peers)) : []),
    [contactQuery, match, peers],
  );
  async function search(before?: number) {
    const run = ++seq.current;
    setBusy(true);
    setError("");
    try {
      const page = await messageApi.search({
        filter: {
          query,
          before,
          starred,
          files: kind === "all" ? null : kind === "files",
        },
      });
      if (run !== seq.current) return;
      setHits((old) => (before ? [...old, ...page.hits] : page.hits));
      setMore(page.next);
      setShown(query);
    } catch (e) {
      if (run === seq.current) setError(String(e));
    } finally {
      if (run === seq.current) setBusy(false);
    }
  }
  useEffect(() => {
    if (kind === "contacts" || (!query && !starred) || !isTauri()) {
      seq.current++;
      setHits([]);
      setMore(null);
      setShown(query);
      return;
    }
    const timer = setTimeout(() => void search(), query ? 150 : 0);
    return () => clearTimeout(timer);
  }, [query, kind, starred]);
  async function toggle(key: string, m: Message) {
    try {
      await manage(key, { action: "star", ids: [m.id], value: !m.starred });
      setHits((old) =>
        starred
          ? old.filter((h) => h.message.id !== m.id)
          : old.map((h) =>
              h.message.id === m.id
                ? { ...h, message: { ...m, starred: !m.starred } }
                : h,
            ),
      );
    } catch (e) {
      setError(String(e));
    }
  }
  if (!query && !starred)
    return (
      <div className="library-empty">
        <Search />
        输入昵称、IP、消息内容或文件名
      </div>
    );
  return (
    <div className="library-results">
      {contacts.length > 0 && (
        <>
          <h3>联系人 · {contacts.length}</h3>
          {contacts.slice(0, kind === "all" ? 4 : undefined).map((p) => (
            <button
              key={p.key}
              className="result-row w-full"
              data-result
              onClick={() => open(p.key)}
            >
              <span className="result-icon">
                <UserRound />
              </span>
              <span className="flex-1 truncate">
                {displayName(p)}{" "}
                <small>{p.seat ? "群聊" : displayEndpoint(p)}</small>
              </span>
              <ChevronRight />
            </button>
          ))}
        </>
      )}
      {hits.length > 0 && (
        <h3>
          {starred ? "已收藏" : kind === "files" ? "文件与图片" : "聊天记录"}
        </h3>
      )}
      {hits.map(({ key, message: m }) => {
        const name = peers[key] ? displayName(peers[key]) : "离线联系人";
        const Icon = m.transfer
          ? m.transfer.folder
            ? Folder
            : isImage(m.transfer)
              ? ImageIcon
              : FileText
          : MessageSquare;
        const i = query
          ? m.text.toLowerCase().indexOf(query.toLowerCase())
          : -1;
        return (
          <div className="result-row" key={m.id}>
            <button
              className="flex flex-1 items-center gap-3 min-w-0 text-left"
              data-result
              onClick={() => open(key, m.id)}
            >
              <span className="result-icon">
                <Icon />
              </span>
              <span className="min-w-0 flex-1">
                <small className="flex gap-2">
                  <span className="truncate">
                    {name} ·{" "}
                    {m.status ? "我发送" : m.details?.author.nick || "我接收"}
                  </span>
                  <time className="ml-auto shrink-0">{date.format(m.at)}</time>
                </small>
                <span className="block truncate">
                  {i < 0 ? (
                    flattenFaces(m.text)
                  ) : (
                    <>
                      {i > 18 ? "…" : ""}
                      {m.text.slice(Math.max(i - 18, 0), i)}
                      <mark>{m.text.slice(i, i + query.length)}</mark>
                      {m.text.slice(i + query.length)}
                    </>
                  )}
                </span>
              </span>
            </button>
            <Button
              variant="ghost"
              size="icon-sm"
              aria-label={m.starred ? "取消收藏" : "收藏消息"}
              onClick={() => toggle(key, m)}
            >
              <Star className={m.starred ? "gold" : ""} />
            </Button>
          </div>
        );
      })}
      {error && (
        <p role="alert" className="file-error">
          {error}
        </p>
      )}
      {!error && !contacts.length && !hits.length && shown === query && (
        <div className="library-empty">
          <Star />
          {starred && !query ? "右键消息可收藏" : "未找到匹配的内容"}
        </div>
      )}
      {more !== null && shown === query && (
        <Button
          variant="ghost"
          className="w-full"
          disabled={busy}
          onClick={() => search(more)}
        >
          {busy ? "查找中…" : "加载更多结果"}
        </Button>
      )}
    </div>
  );
}

export function Library({
  starred,
  open,
}: {
  starred: boolean;
  open: (key: string, id?: number) => void;
}) {
  const [text, setText] = useState("");
  const [query, setQuery] = useState("");
  const [kind, setKind] = useState<Kind>("all");
  const field = (
    <Input
      autoFocus
      type="search"
      aria-label={starred ? "搜索收藏" : "全局搜索"}
      placeholder={starred ? "搜索" : "搜索联系人、消息、文件"}
      value={text}
      // Pinyin typed into an IME isn't a query yet: search on commit.
      onChange={(e) => {
        setText(e.target.value);
        if (!(e.nativeEvent as InputEvent).isComposing)
          setQuery(e.target.value);
      }}
      onCompositionEnd={(e) => setQuery(e.currentTarget.value)}
    />
  );
  return (
    <div
      className="palette"
      data-kind={starred ? "stars" : "search"}
      // ↑↓ walk the results from the field; Enter opens the focused one.
      onKeyDown={(e) => {
        if (e.key !== "ArrowDown" && e.key !== "ArrowUp") return;
        const rows = Array.from(
          e.currentTarget.querySelectorAll<HTMLElement>("[data-result]"),
        );
        const field = e.currentTarget.querySelector<HTMLElement>("input");
        const all = field ? [field, ...rows] : rows;
        const at = all.indexOf(document.activeElement as HTMLElement);
        const next = all[at + (e.key === "ArrowDown" ? 1 : -1)];
        if (!next) return;
        e.preventDefault();
        next.focus();
      }}
    >
      {starred ? (
        <>
          <div className="palette-title">
            <DialogTitle>收藏夹</DialogTitle>
          </div>
          <label className="palette-field palette-filter">
            <Search aria-hidden />
            {field}
          </label>
        </>
      ) : (
        <label className="palette-field">
          <DialogTitle className="sr-only">全局搜索</DialogTitle>
          <Search aria-hidden />
          {field}
          <kbd>Esc</kbd>
        </label>
      )}
      <div className="task-toggle">
        {(Object.keys(kinds) as Kind[])
          .filter((k) => !starred || k !== "contacts")
          .map((k) => (
            <button
              aria-pressed={k === kind}
              key={k}
              onClick={() => setKind(k)}
            >
              {kinds[k]}
            </button>
          ))}
      </div>
      <Results
        key={kind}
        kind={kind}
        query={query.trim()}
        starred={starred}
        open={open}
      />
      {!starred && (
        <footer className="palette-keys">
          <span>↑↓ 选择</span>
          <span>↵ 打开</span>
          <span>支持拼音和首字母</span>
        </footer>
      )}
    </div>
  );
}
