import { useMemo, useState, useEffect, useRef } from "react";
import { Check, Users } from "lucide-react";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import {
  Dialog,
  DialogContent,
  DialogTitle,
  DialogHeader,
  DialogDescription,
  DialogFooter,
} from "@/components/ui/dialog";
import type { Contact, Message } from "@/types/session";
import {
  canFolders,
  displayName,
  takesFolders,
  useSession,
} from "@/stores/session";
import { groupType } from "@/lib/rooms";
import { useContactSearch } from "@/lib/contactSearch";
import { TranscriptRows } from "./TranscriptCard";
import { entry, pages } from "@/lib/transcript";
import {
  cardSupported,
  eligible,
  unchanged,
  plan,
  submitSelection,
  type Job,
  type Failure,
} from "@/lib/forwarding";
import { destination, safeCandidates } from "@/lib/recipientDelivery";

export function ForwardDialog({
  person,
  items,
  close,
}: {
  person: Contact;
  items: Message[];
  close: () => void;
}) {
  const peers = useSession((s) => s.peers);
  const [query, search] = useState("");
  const [to, choose] = useState<Contact[]>([]);
  const [merged, merge] = useState(false);
  const [busy, wait] = useState(false);
  const [report, setReport] = useState<{
    total: number;
    failed: Failure[];
  } | null>(null);
  const [done, progress] = useState(0);
  const alive = useRef(true);
  useEffect(() => {
    alive.current = true;
    return () => {
      alive.current = false;
    };
  }, []);
  const [ordered] = useState(() =>
    [...items].sort((a, b) => a.at - b.at || a.id - b.id),
  );
  const [entries] = useState(() => {
    const s = useSession.getState();
    return ordered.map((m) => entry(m, person, s.customNick || s.deviceNick));
  });
  const chunks = useMemo(
    () => (merged ? pages(entries) : []),
    [entries, merged],
  );
  const files = ordered.filter((m) => m.transfer).length;
  // Folders go to contacts that take them and to groups that can post one.
  const folders = ordered.some((m) => m.transfer?.folder);
  const match = useContactSearch(query);
  const candidates = useMemo(
    () =>
      safeCandidates(Object.values(peers)).filter(
        (p) =>
          p.key !== person.key &&
          eligible(p, files > 0) &&
          (!folders || (p.seat ? canFolders(p) : takesFolders(p))),
      ),
    [peers, person.key, files, folders],
  );
  const stale = to.some(
    (p) =>
      !candidates.includes(peers[p.key]) ||
      !unchanged(p, peers[p.key], files > 0),
  );
  const options = useMemo(() => match(candidates), [match, candidates]);
  const total = to.length * (merged ? chunks.length + files : ordered.length);
  async function send() {
    if (busy) return;
    const jobs: Job[] = report
      ? report.failed.map((f) => f.job)
      : plan(to, ordered, chunks);
    wait(true);
    progress(0);
    const failed = await submitSelection(person.key, jobs, (count) =>
      progress((n) => n + count),
    );
    if (!alive.current) return;
    wait(false);
    if (!failed.length && !report) {
      close();
      return;
    }
    setReport({ total, failed });
  }
  return (
    <Dialog
      open
      onOpenChange={(v) => {
        if (!v && !busy) close();
      }}
    >
      <DialogContent
        className="action-dialog forward-dialog"
        showCloseButton={!busy}
      >
        <DialogHeader>
          <DialogTitle>转发消息</DialogTitle>
          <DialogDescription>
            {report
              ? "已提交的不会重复提交"
              : merged
                ? "内网通和旧客户端收到文字记录"
                : "按原顺序发送"}
          </DialogDescription>
        </DialogHeader>
        {report ? (
          <>
            <p role="status">
              已提交 {report.total - report.failed.length} 项，失败{" "}
              {report.failed.length} 项
            </p>
            <div className="message-review">
              {report.failed.map(({ job, reason }, i) => (
                <p key={i}>
                  {displayName(job.peer)} · {job.label} · {reason}
                </p>
              ))}
            </div>
          </>
        ) : (
          <>
            <div className="forward-mode">
              {["逐条转发", "合并转发"].map((label, i) => (
                <Button
                  key={label}
                  disabled={busy}
                  variant="ghost"
                  aria-pressed={merged === !!i}
                  onClick={() => merge(!!i)}
                >
                  {label}
                </Button>
              ))}
            </div>
            <div className="message-review">
              {merged ? (
                <TranscriptRows entries={entries} />
              ) : (
                entries.map((row, i) => <p key={i}>{row.body}</p>)
              )}
            </div>
            <p className="hint">
              {ordered.length} 条
              {merged ? " · " + chunks.length + " 段记录" : ""}
              {files > 0 ? " · " + files + " 个附件需对方接收" : ""}
            </p>
            <Input
              type="search"
              disabled={busy}
              aria-label="搜索收件人"
              placeholder="搜索联系人、IP 或群聊"
              value={query}
              onChange={(e) => search(e.target.value)}
            />
            <div className="recipient-list">
              {options.map((p) => {
                const selected = to.some((t) => t.key === p.key);
                return (
                  <button
                    key={p.key}
                    disabled={busy || (!selected && to.length >= 32)}
                    aria-pressed={selected}
                    onClick={() =>
                      choose((v) =>
                        selected ? v.filter((t) => t.key !== p.key) : [...v, p],
                      )
                    }
                  >
                    <span className="avatar" aria-hidden="true">
                      {p.seat ? (
                        <Users size={16} />
                      ) : (
                        Array.from(displayName(p))[0]
                      )}
                    </span>
                    <span className="truncate">{displayName(p)}</span>
                    <small>
                      {p.seat ? groupType(p.seat) : p.addr.split(":")[0]}
                      {destination(p, files > 0)?.wait && " · 待发"}
                      {merged
                        ? cardSupported(p)
                          ? " · 记录卡"
                          : " · 文本"
                        : ""}
                    </small>
                    {selected && <Check size={16} />}
                  </button>
                );
              })}
              {!options.length && (
                <p className="hint">暂无匹配的联系人或已加入的群聊</p>
              )}
            </div>
            {to.length > 0 && (
              <div className="forward-to">
                发送给{" "}
                {to.map((p) => (
                  <button
                    key={p.key}
                    disabled={busy}
                    title="移除收件人"
                    onClick={() =>
                      choose((v) => v.filter((t) => t.key !== p.key))
                    }
                  >
                    {displayName(p)}
                    {peers[p.key] &&
                      destination(peers[p.key], files > 0)?.wait &&
                      " · 待发"}{" "}
                    ×
                  </button>
                ))}
              </div>
            )}
            {stale && (
              <p role="alert" className="file-error">
                接收方已离线或已变化，移除后重选
              </p>
            )}
          </>
        )}
        <DialogFooter>
          <Button variant="outline" disabled={busy} onClick={close}>
            {report ? "完成" : "取消"}
          </Button>
          {(!report || report.failed.length > 0) && (
            <Button
              disabled={busy || (!report && (!to.length || stale))}
              onClick={send}
            >
              {busy
                ? "正在提交 " + done + "/" + (report?.failed.length ?? total)
                : report
                  ? "仅重试失败项（" + report.failed.length + "）"
                  : "确认转发"}
            </Button>
          )}
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}
