import { messageApi } from "@/api/messages";
import { groupApi } from "@/api/groups";
import type { Contact, Message } from "@/types/session";
import { canFiles, canText, peerInfo, useSession } from "@/stores/session";
import { target } from "@/features/groups/rooms";
import { heading } from "@/features/chat/transcript";

export function eligible(p: Contact, files: boolean) {
  return (
    p.online &&
    !p.changed &&
    (p.seat
      ? p.seat.state === "active" && (!p.seat.native || p.seat.native.synced)
      : canText(p) && (!files || canFiles(p)))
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
export async function submit(key: string, job: Job) {
  const state = useSession.getState();
  const p = state.peers[job.peer.key];
  if (!state.mode || !unchanged(job.peer, p, job.text === undefined))
    throw Error("接收方离线或身份、群成员已变化，请重新核对");
  if (
    state.selected !== key ||
    job.ids.some((id) => state.page.messages.find((m) => m.id === id)?.recalled)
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
