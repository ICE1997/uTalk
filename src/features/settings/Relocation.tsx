import { contactApi } from "@/api/contacts";
import { useShallow } from "zustand/react/shallow";
import { Select } from "@/components/ui/select";
import { useEffect, useState } from "react";
import { ArrowRight, Link2 } from "lucide-react";
import {
  Dialog,
  DialogContent,
  DialogHeader,
  DialogTitle,
  DialogDescription,
  DialogFooter,
} from "@/components/ui/dialog";
import { Button } from "@/components/ui/button";
import type { Contact } from "@/types/session";
import { applyRelocation, displayName, useSession } from "@/stores/session";
import { useDrafts } from "@/stores/drafts";

function nativeKey(p: Contact) {
  return (
    p.nwt_uid &&
    p.key === "nwt:" + p.addr + ":" + p.nwt_uid &&
    !p.changed &&
    !p.fingerprint &&
    !p.node &&
    !p.seat
  );
}

function labelsConflict(source: Contact, dest: Contact) {
  return (["alias", "category"] as const).some(
    (k) =>
      source.details?.[k] &&
      dest.details?.[k] &&
      source.details[k] !== dest.details[k],
  );
}

export function MoveHint({ person }: { person: Contact }) {
  const linked = useSession(
    useShallow((s) =>
      Object.values(s.peers).filter(
        (p) =>
          p.addr !== person.addr &&
          nativeKey(p) &&
          p.nwt_uid === person.nwt_uid &&
          p.online !== person.online,
      ),
    ),
  );
  const drafts = useDrafts((s) => s.entries);
  const [dismissed, dismiss] = useState("");
  if (!nativeKey(person)) return null;
  const other = linked.find(
    (p) => p.online || p.last || p.details || drafts[p.key],
  );
  if (!other) return null;
  const [source, dest] = person.online ? [other, person] : [person, other];
  const key = source.key + "|" + dest.key;
  if (key === dismissed || !dest.native_chat || !dest.native_profile)
    return null;
  return (
    <MergeNotice
      key={key}
      source={source}
      dest={dest}
      close={() => dismiss(key)}
    />
  );
}

function MergeNotice({
  source,
  dest,
  close,
}: {
  source: Contact;
  dest: Contact;
  close: () => void;
}) {
  const [open, setOpen] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const [preferOld, setOld] = useState(false);
  const conflict = labelsConflict(source, dest);
  // The backend usually merges on its own right after the handshake.
  // Only offer the banner once it has had time to do so.
  const [due, setDue] = useState(false);
  useEffect(() => {
    const timer = setTimeout(() => setDue(true), 1500);
    return () => clearTimeout(timer);
  }, []);
  const ip = (p: Contact) => p.addr.split(":")[0];
  async function merge() {
    if (busy) return;
    setBusy(true);
    setError("");
    try {
      applyRelocation(
        await contactApi.merge({
          request: {
            old: source.addr,
            current: dest.addr,
            uid: dest.nwt_uid,
            last: source.last?.id ?? null,
            preferOld,
          },
        }),
      );
    } catch (e) {
      setError(String(e));
      setBusy(false);
    }
  }
  if (!due) return null;
  return (
    <>
      <div className="move-hint">
        <Link2 size={16} />
        <span>
          发现相同设备标识 · {ip(source)} → {ip(dest)}
        </span>
        <Button size="sm" variant="outline" onClick={() => setOpen(true)}>
          核对合并
        </Button>
        <Button size="sm" variant="ghost" onClick={close}>
          暂不合并
        </Button>
      </div>
      <Dialog
        open={open}
        onOpenChange={(v) => {
          if (!busy) setOpen(v);
        }}
      >
        <DialogContent>
          <DialogHeader>
            <DialogTitle>合并内网通会话</DialogTitle>
            <DialogDescription>
              合并后无法拆分，两个地址的 MCP 授权将撤销。
            </DialogDescription>
          </DialogHeader>
          <div className="move-pair">
            {[source, dest].map((p, i) => (
              <div key={p.key}>
                <small>{i ? "当前地址" : "原地址"}</small>
                <strong>{displayName(p)}</strong>
                <code>{ip(p)}</code>
                <small>{p.details?.category || p.group || "未分组"}</small>
              </div>
            ))}
            <ArrowRight size={16} />
          </div>
          <p className="text-sm wrap-anywhere">
            向本人核对设备标识 <code>{dest.nwt_uid}</code>
          </p>
          <p className="text-sm">
            历史、收藏、草稿、待发、备注和免打扰将归入当前会话。
          </p>
          {conflict && (
            <label className="text-sm">
              备注或个人分组冲突时
              <Select
                className="ml-2"
                value={preferOld ? "old" : "new"}
                onChange={(e) => setOld(e.target.value === "old")}
              >
                <option value="new">保留当前地址的设置</option>
                <option value="old">优先使用原地址的设置</option>
              </Select>
            </label>
          )}
          {error && (
            <p role="alert" className="file-error">
              {error}
            </p>
          )}
          <DialogFooter>
            <Button
              disabled={busy}
              variant="outline"
              onClick={() => setOpen(false)}
            >
              取消
            </Button>
            <Button disabled={busy} onClick={() => void merge()}>
              {busy ? "正在合并…" : "确认合并"}
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>
    </>
  );
}
