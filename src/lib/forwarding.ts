import { messageApi } from "@/api/messages";
import { groupApi } from "@/api/groups";
import type { Contact, Message } from "@/types/session";
import { peerInfo, useSession, useView } from "@/stores/session";
import {
  destination,
  directCandidate,
  safeCandidates,
} from "./recipientDelivery";
import { target } from "@/features/groups/rooms";
import { heading } from "@/features/chat/transcript";

export function eligible(p: Contact, files: boolean) {
  return (
    !p.changed &&
    (p.seat
      ? p.online &&
        p.seat.state === "active" &&
        (!p.seat.native || p.seat.native.synced)
      : directCandidate(p, files))
  );
}
export const cardSupported = (p: Contact) =>
  p.seat ? !p.seat.native : !!p.fingerprint;
export function unchanged(
  p: Contact,
  current: Contact | undefined,
  files: boolean,
) {
  if (!current || !eligible(current, files)) return false;
  if (p.seat)
    return (
      !!current.seat &&
      p.seat.me === current.seat.me &&
      p.seat.room.id === current.seat.room.id &&
      p.seat.room.version === current.seat.room.version &&
      p.seat.room.members
        .map((m) => m.id + ":" + m.joined)
        .sort()
        .join(",") ===
        current.seat.room.members
          .map((m) => m.id + ":" + m.joined)
          .sort()
          .join(",")
    );
  if (destination(p, files)) {
    return (
      !!destination(current, files) &&
      p.key === current.key &&
      (p.fingerprint
        ? p.fingerprint === current.fingerprint
        : p.nwt_uid === current.nwt_uid && p.addr === current.addr)
    );
  }
  return (
    !current.seat &&
    p.addr === current.addr &&
    p.node === current.node &&
    p.fingerprint === current.fingerprint &&
    p.nwt_uid === current.nwt_uid &&
    p.user === current.user &&
    p.host === current.host
  );
}
export type Job = {
  peer: Contact;
  label: string;
  ids: number[];
  text?: string;
};
export type Failure = { job: Job; reason: string };
export function plan(
  recipients: Contact[],
  items: Message[],
  pages: string[],
): Job[] {
  return recipients.flatMap((peer) => {
    const jobs: Job[] = pages.map((body, i) => ({
      peer,
      label: "记录 " + (i + 1) + "/" + pages.length,
      ids: items.map((m) => m.id),
      text: heading(i + 1, pages.length, cardSupported(peer)) + body,
    }));
    for (const [i, m] of items.entries()) {
      if (m.transfer)
        jobs.push({ peer, label: m.transfer.file.name, ids: [m.id] });
      else if (!pages.length)
        jobs.push({
          peer,
          label: "第 " + (i + 1) + " 条",
          ids: [m.id],
          text: m.text,
        });
    }
    return jobs;
  });
}
async function submit(key: string, job: Job) {
  const state = useSession.getState();
  const p = state.peers[job.peer.key];
  if (!state.mode || !unchanged(job.peer, p, job.text === undefined))
    throw Error("接收方离线或身份、群成员已变化，请重新核对");
  const view = useView.getState();
  if (
    view.selected !== key ||
    job.ids.some((id) => view.page.messages.find((m) => m.id === id)?.recalled)
  )
    throw Error("原消息已撤回或会话已切换");
  const room = p.seat && target(p.seat);
  if (job.text === undefined)
    return messageApi.forwardFile({
      key,
      id: job.ids[0],
      peer: peerInfo(p),
      room,
    });
  const source = { key, ids: job.ids };
  const text = job.text;
  if (room)
    return groupApi.post({
      room,
      text,
      mentions: [],
      reply: null,
      source,
    });
  if (
    !p.native_chat &&
    p.charset === "Gbk" &&
    !(await messageApi.canEncode({ text, charset: p.charset }))
  )
    throw Error("对方的 GBK 编码无法显示部分字符");
  return messageApi.send({ peer: peerInfo(p), text, source });
}

// A recipient's complete selection is submitted in order. Pending transcripts
// and their attachments are inserted atomically, with no path from the WebView.
export async function submitSelection(
  key: string,
  jobs: Job[],
  progress: (count: number) => void,
) {
  const groups = new Map<string, Job[]>();
  for (const job of jobs) {
    const list = groups.get(job.peer.key) ?? [];
    list.push(job);
    groups.set(job.peer.key, list);
  }
  const allowed = new Set(
    safeCandidates(Object.values(useSession.getState().peers)),
  );
  async function deliver(list: Job[]): Promise<Failure[]> {
    const first = list[0];
    const state = useSession.getState();
    const p = state.peers[first.peer.key];
    const files = list.some((job) => job.text === undefined);
    if (
      !allowed.has(p) ||
      !unchanged(first.peer, p, files) ||
      useView.getState().selected !== key
    )
      return list.map((job) => ({
        job,
        reason: "接收方或会话已变化，请重新核对",
      }));
    const to = destination(p, files);
    if (to) {
      try {
        const result = await messageApi.forwardDirect({
          plan: {
            source: key,
            peer: peerInfo(p),
            target: to,
            items: list.map(({ ids, text }) => ({ ids, text })),
          },
        });
        return list.flatMap((job, i) => {
          const reason = result.errors[i];
          return reason ? [{ job, reason }] : [];
        });
      } catch (e) {
        return list.map((job) => ({ job, reason: String(e) }));
      } finally {
        progress(list.length);
      }
    }
    const failures: Failure[] = [];
    for (const job of list) {
      try {
        await submit(key, job);
      } catch (e) {
        failures.push({ job, reason: String(e) });
      }
      progress(1);
    }
    return failures;
  }
  return (await Promise.all(Array.from(groups.values(), deliver))).flat();
}
