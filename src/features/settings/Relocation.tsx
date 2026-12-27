import { Select } from "@/components/ui/select";
import { useState } from "react";
import { invoke } from "@tauri-apps/api/core";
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
import type { Contact, Details } from "@/types/session";
import { displayName, useSession } from "@/stores/session";
import { useAppearance } from "@/stores/appearance";
import { useDrafts, relocateDraft } from "@/stores/drafts";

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

export function MoveHint({
  person,
  refresh,
}: {
  person: Contact;
  refresh: () => void;
}) {
  const peers = useSession((s) => s.peers);
  const drafts = useDrafts((s) => s.entries);
  const [dismissed, dismiss] = useState("");
  if (!nativeKey(person)) return null;
  const linked = Object.values(peers).filter(
    (p) =>
      p.addr !== person.addr &&
      nativeKey(p) &&
      p.nwt_uid === person.nwt_uid &&
      p.online !== person.online,
  );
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
      refresh={refresh}
    />
  );
}

type Change = {
  profile?: Details | null;
  unread: number;
  first_unread: number | null;
  muted: boolean;
};
function MergeNotice({
  source,
  dest,
  close,
  refresh,
}: {
  source: Contact;
  dest: Contact;
  close: () => void;
  refresh: () => void;
}) {
  const [open, setOpen] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const [preferOld, setOld] = useState(false);
  const drafts = useDrafts((s) => s.entries);
  const conflict = drafts[source.key] && drafts[dest.key];
  const labelsConflict = (["alias", "category"] as const).some(
    (k) =>
      source.details?.[k] &&
      dest.details?.[k] &&
      source.details[k] !== dest.details[k],
  );
  const ip = (p: Contact) => p.addr.split(":")[0];
  async function merge() {
    if (busy || conflict) return;
    setBusy(true);
    setError("");
    try {
      const result = await invoke<Change>("merge_native", {
        request: {
          old: source.addr,
          current: dest.addr,
          uid: dest.nwt_uid,
          last: source.last?.id ?? null,
          preferOld,
        },
      });
      relocateDraft(source.key, dest);
      const { pins, reorder } = useAppearance.getState();
      if (pins.includes(source.key))
        reorder([
          ...new Set(pins.map((k) => (k === source.key ? dest.key : k))),
        ]);
      useSession.setState((s) => {
        const peers = { ...s.peers };
        const next = peers[dest.key] ?? { ...dest, online: false };
        delete peers[source.key];
        const last =
          (source.last?.id ?? 0) > (next.last?.id ?? 0)
            ? source.last
            : next.last;
        const arrived = (next.last?.id ?? 0) > (dest.last?.id ?? 0);
        peers[dest.key] = {
          ...next,
          details: result.profile ?? undefined,
          last,
          hidden: false,
          unread: arrived
            ? Math.max(next.unread, result.unread)
            : result.unread,
          first_unread: result.first_unread ?? next.first_unread,
        };
        const muted = s.muted.filter((k) => k !== source.key && k !== dest.key);
        if (result.muted) muted.push(dest.key);
        return {
          peers,
          muted,
          transfers: s.transfers.map((t) =>
            t.key === source.key ? { ...t, key: dest.key } : t,
          ),
        };
      });
      const state = useSession.getState();
      if (state.selected === source.key) state.select(dest.key);
      else if (state.selected === dest.key) {
        refresh();
        void state.load("");
      }
    } catch (e) {
      setError(String(e));
      setBusy(false);
    }
  }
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
              设备标识由对方上报。请先向本人核对地址，合并后无法自动拆分，两个地址的
              MCP 会话授权将撤销。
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
          <p className="text-sm wrap-anywhere">设备标识 · {dest.nwt_uid}</p>
          <p className="text-sm">
            历史、收藏、草稿、备注和免打扰设置将归入当前会话。不会发送消息、重试文件或转移图片自动接收权限。有待发送消息或附件时请先处理原队列。
          </p>
          {labelsConflict && (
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
          {(error || conflict) && (
            <p role="alert" className="file-error">
              {error || "两个会话都有草稿，请先保存或清空其中一份。"}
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
            <Button disabled={busy || !!conflict} onClick={() => void merge()}>
              {busy ? "正在合并…" : "已核对，确认合并"}
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>
    </>
  );
}
