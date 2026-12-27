import { messageApi } from "@/api/messages";
import { useEffect, useState } from "react";
import { MessagesSquare, Pencil, Trash2, Plus } from "lucide-react";
import {
  Dialog,
  DialogContent,
  DialogTitle,
  DialogHeader,
  DialogDescription,
  DialogFooter,
} from "@/components/ui/dialog";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import {
  usePersonal,
  refreshPhrases,
  matching,
  type Phrase,
} from "@/stores/personal";
import { mod } from "@/lib/platform";

export function Phrases({
  insert,
  disabled,
}: {
  insert: (s: string) => void;
  disabled: boolean;
}) {
  const [open, setOpen] = useState(false);
  useEffect(() => {
    const toggle = (event: KeyboardEvent) => {
      if (
        (event.ctrlKey || event.metaKey) &&
        event.key === "/" &&
        !event.isComposing &&
        !disabled &&
        !document.querySelector('[role="dialog"]:not([data-closed])')
      ) {
        event.preventDefault();
        setOpen(true);
      }
    };
    window.addEventListener("keydown", toggle);
    return () => window.removeEventListener("keydown", toggle);
  }, [disabled]);
  return (
    <>
      <Button
        size="icon"
        variant="ghost"
        disabled={disabled}
        aria-label="常用语"
        title={`常用语（${mod} + /）`}
        onClick={() => setOpen(true)}
      >
        <MessagesSquare />
      </Button>
      {open && (
        <PhraseBook
          close={() => setOpen(false)}
          insert={insert}
          disabled={disabled}
        />
      )}
    </>
  );
}
function PhraseBook({
  close,
  insert,
  disabled,
}: {
  close: () => void;
  insert: (s: string) => void;
  disabled: boolean;
}) {
  const phrases = usePersonal((s) => s.phrases);
  const [query, search] = useState("");
  const [category, filter] = useState("");
  const [draft, edit] = useState<Phrase | null>(null);
  const [remove, confirm] = useState(false);
  const [error, fail] = useState("");
  const [busy, wait] = useState(false);
  const categories = Array.from(new Set(phrases.map((p) => p.category)));
  const rows = matching(phrases, query).filter(
    (p) => !category || p.category === category,
  );
  function change(p: Phrase | null, del = false) {
    edit(p);
    confirm(del);
    fail("");
  }
  async function save() {
    if (!draft || busy) return;
    wait(true);
    try {
      if (remove) await messageApi.removePhrase({ id: draft.id });
      else await messageApi.savePhrase({ ...draft, id: draft.id || null });
      await refreshPhrases();
      filter("");
      search("");
      change(null);
    } catch (e) {
      fail(String(e));
    } finally {
      wait(false);
    }
  }
  return (
    <Dialog
      open
      onOpenChange={(v) => {
        if (!v && !busy) close();
      }}
    >
      <DialogContent className="action-dialog phrase-book" finalFocus={false}>
        <DialogHeader>
          <DialogTitle>
            {!draft
              ? "常用语"
              : remove
                ? "删除常用语"
                : draft.id
                  ? "编辑常用语"
                  : "新增常用语"}
          </DialogTitle>
          <DialogDescription>
            {!draft
              ? "点击插入到光标处。输入 / 加关键词也能查找。"
              : remove
                ? "删除后无法恢复。"
                : "仅保存在本机。分类最多 24 字，正文最多 1000 字。"}
          </DialogDescription>
        </DialogHeader>
        {!draft ? (
          <>
            <div className="flex gap-2">
              <Input
                aria-label="搜索常用语"
                placeholder="搜索分类或正文"
                type="search"
                value={query}
                onChange={(e) => search(e.target.value)}
              />
              <Button
                onClick={() =>
                  change({ id: 0, category: category || "日常", body: "" })
                }
              >
                <Plus />
                新增
              </Button>
            </div>
            <div className="phrase-filters">
              {["", ...categories].map((c) => (
                <Button
                  key={c}
                  variant={category === c ? "secondary" : "ghost"}
                  size="sm"
                  aria-pressed={category === c}
                  onClick={() => filter(c)}
                >
                  {c || "全部"}
                </Button>
              ))}
            </div>
            <div className="phrase-list">
              {rows.map((p) => (
                <div key={p.id}>
                  <button
                    className="phrase-insert"
                    disabled={disabled}
                    onClick={() => {
                      close();
                      requestAnimationFrame(() => insert(p.body));
                    }}
                  >
                    <small>{p.category}</small>
                    <span>{p.body}</span>
                  </button>
                  <Button
                    size="icon-sm"
                    variant="ghost"
                    aria-label="编辑常用语"
                    onClick={() => change(p)}
                  >
                    <Pencil />
                  </Button>
                  <Button
                    size="icon-sm"
                    variant="ghost"
                    aria-label="删除常用语"
                    onClick={() => change(p, true)}
                  >
                    <Trash2 />
                  </Button>
                </div>
              ))}
              {!rows.length && <p className="hint">没有匹配的常用语</p>}
            </div>
          </>
        ) : (
          <>
            {remove ? (
              <div className="message-review whitespace-pre-wrap wrap-anywhere">
                {draft.body}
              </div>
            ) : (
              <>
                <label>
                  分类
                  <Input
                    list="phrase-categories"
                    maxLength={24}
                    value={draft.category}
                    onChange={(e) =>
                      edit({ ...draft, category: e.target.value })
                    }
                  />
                </label>
                <datalist id="phrase-categories">
                  {categories.map((c) => (
                    <option key={c} value={c} />
                  ))}
                </datalist>
                <label>
                  正文
                  <textarea
                    aria-label="正文"
                    className="mt-1 w-full rounded-lg border p-2"
                    rows={5}
                    maxLength={1000}
                    value={draft.body}
                    onChange={(e) => edit({ ...draft, body: e.target.value })}
                  />
                </label>
              </>
            )}
            <DialogFooter>
              <Button
                variant="outline"
                disabled={busy}
                onClick={() => change(null)}
              >
                返回
              </Button>
              <Button
                variant={remove ? "destructive" : "default"}
                disabled={busy || !draft.body.trim() || !draft.category.trim()}
                onClick={save}
              >
                {remove ? "确认删除" : "保存"}
              </Button>
            </DialogFooter>
          </>
        )}
        {error && (
          <p role="alert" className="file-error">
            {error}
          </p>
        )}
      </DialogContent>
    </Dialog>
  );
}
