import { useState, useMemo } from "react";
import type { Contact, Session } from "@/types/session";
import { useSession, canText, canFiles } from "@/stores/session";
import type { Seat } from "@/types/rooms";
import { classicMemberId, joined, utalkNodes } from "@/lib/rooms";
import { useShallow } from "zustand/react/shallow";
import { directCandidate, safeCandidates } from "@/lib/recipientDelivery";

// 通讯录只在 peers 变化时重新筛选，传输进度、历史分页等通知可复用上次结果。
function selectContacts<T>(project: (peers: Session["peers"]) => T) {
  let previous: Session["peers"] | undefined;
  let result: T;
  return ({ peers }: Session) => {
    if (previous !== peers) {
      result = project(peers);
      previous = peers;
    }
    return result;
  };
}

const live = (peers: Record<string, Contact>) =>
  Object.values(peers).filter(
    (p) => !p.seat && p.online && canText(p) && !p.changed,
  );

function fileMembers(peers: Record<string, Contact>, seat: Seat) {
  const members = new Set(joined(seat).map((m) => m.id));
  members.delete(seat.me);
  return live(peers).filter((p) => {
    const id = classicMemberId(p);
    return !!id && members.has(id) && canFiles(p);
  });
}

export function useDeliveryNodes(active: boolean) {
  const selector = useMemo(
    () => (active ? selectContacts(utalkNodes) : () => null),
    [active],
  );
  return useSession(useShallow(selector));
}

export function useRoomPresence(seat: Seat) {
  const selector = useMemo(
    () =>
      selectContacts((peers) => {
        const ids = new Set<string>();
        for (const contact of live(peers)) {
          const id = seat.native ? classicMemberId(contact) : contact.node;
          if (id) ids.add(id);
        }
        return seat.room.members.filter((m) => ids.has(m.id)).map((m) => m.id);
      }),
    [seat],
  );
  const files = useMemo(
    () =>
      selectContacts(
        (peers) => !!seat.native && fileMembers(peers, seat).length > 0,
      ),
    [seat],
  );
  const online = useSession(useShallow(selector));
  const canSendFiles = useSession(files);
  return { online, canSendFiles };
}

type RecipientSource = { batch: boolean; base?: Seat; scope?: Seat };
export function useRoomRecipients({ batch, base, scope }: RecipientSource) {
  const mode = useSession((s) => s.mode);
  const only = useSession(
    (s) => s.mode === "lan" && !!s.network?.prefs.nativeOnly,
  );
  const allowClassic = useSession(
    (s) => s.mode === "lan" && s.network?.prefs.nwt !== false,
  );
  const creating = !batch && !base;
  const selector = useMemo(
    () =>
      selectContacts((peers) =>
        scope
          ? fileMembers(peers, scope)
          : batch
            ? safeCandidates(Object.values(peers)).filter((p) =>
                directCandidate(p, false),
              )
            : live(peers).filter((p) => {
                if (base) return base.native ? !!classicMemberId(p) : !!p.node;
                return (
                  (!only && !!p.node) || (allowClassic && !!classicMemberId(p))
                );
              }),
      ),
    [scope, batch, base, only, allowClassic],
  );
  const recipients = useSession(useShallow(selector));
  const max = batch ? 32 : 31;
  const [ids, setIds] = useState(() =>
    scope
      ? recipients.slice(0, max).map((p) => p.key)
      : (base?.room.members.filter((m) => m.id !== base.me).map((m) => m.id) ??
        []),
  );

  // 新建时按会话键勾选，提交时才换成协议 ID，避免同编号的两台设备被同时选中。
  // 编辑时沿用群快照的成员 ID，允许保留已离线的原成员。
  const { keyOf, byId } = useMemo(() => {
    const keyOf = (p: Contact) =>
      batch || !base ? p.key : base.native ? classicMemberId(p)! : p.node!;
    const byId = new Map<string, Contact>();
    for (const p of recipients) {
      const id = keyOf(p);
      if (!byId.has(id)) byId.set(id, p);
    }
    return { keyOf, byId };
  }, [batch, base, recipients]);
  const chosen = ids.map((id) => ({
    id,
    p: byId.get(id),
    m: base?.room.members.find((m) => m.id === id),
  }));
  const native = base
    ? !!base.native
    : creating && (only || chosen.some(({ p }) => p && !p.node));
  const memberIds = creating
    ? chosen.map(({ p }) => p && (native ? classicMemberId(p) : p.node))
    : ids;
  const incompatible =
    creating && native && chosen.some(({ p }) => p && !classicMemberId(p));
  const duplicate = creating && new Set(memberIds).size !== memberIds.length;

  const invalid = chosen.some((x) => !x.p && !x.m);
  const removed =
    base?.room.members.filter((m) => m.id !== base.me && !ids.includes(m.id)) ??
    [];
  const toggle = (id: string) =>
    setIds(ids.includes(id) ? ids.filter((v) => v !== id) : [...ids, id]);

  return {
    mode,
    allowClassic,
    creating,
    recipients,
    batch,
    keyOf,
    ids,
    setIds,
    max,
    chosen,
    native,
    memberIds,
    incompatible,
    duplicate,
    invalid,
    removed,
    toggle,
  };
}
