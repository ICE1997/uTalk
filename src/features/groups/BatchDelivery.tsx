import { groupApi } from "@/api/groups";
import { useState, useEffect, useRef } from "react";
import type { Contact, Message } from "@/types/session";
import {
  useSession,
  watchNotices,
  displayName,
  displayEndpoint,
  peerInfo,
  inProgress,
} from "@/stores/session";
import type { PickedFile } from "@/types/transfers";

type Report = Awaited<ReturnType<typeof groupApi.batch>>[number];
type Tracker = { contact: Contact; messages: Message[]; report?: Report };

export function useBatchDelivery() {
  const [results, setResults] = useState<Tracker[]>([]);
  const stop = useRef<(() => void) | undefined>(undefined);
  useEffect(
    () => () => {
      stop.current?.();
      stop.current = undefined;
    },
    [],
  );
  async function send(
    recipients: Contact[],
    text: string,
    files: PickedFile[],
  ) {
    stop.current?.();
    const tracker: Tracker[] = recipients.map((contact) => ({
      contact,
      messages: [],
    }));
    const byKey = new Map(tracker.map((entry) => [entry.contact.key, entry]));
    const names = new Set(files.map((file) => file.name));
    const update = () =>
      setResults(tracker.map((t) => ({ ...t, messages: [...t.messages] })));

    // 回执和文件进度可能比群发命令先返回，先订阅、再发送。结果页关闭前继续接收更新。
    const unsubscribe = watchNotices((event) => {
      if (!("key" in event)) return;
      const entry = byKey.get(event.key);
      if (!entry) return;
      if (event.type === "message") {
        const message = event.message;
        if (!message.status) return;
        if (
          message.transfer
            ? !names.has(message.transfer.file.name)
            : message.text !== text
        )
          return;
        entry.messages.push(message);
      } else if (event.type === "receipt") {
        entry.messages = entry.messages.map((m) =>
          m.id === event.id
            ? { ...m, status: event.delivered ? "delivered" : "timeout" }
            : m,
        );
      } else if (event.type === "transfer") {
        entry.messages = entry.messages.map((m) =>
          m.transfer?.uid === event.item.uid
            ? { ...m, transfer: event.item }
            : m,
        );
      } else return;
      if (entry.report) update();
    });
    stop.current = unsubscribe;
    try {
      const reports = await groupApi.batch({
        peers: recipients.map((contact) => peerInfo(contact)),
        text,
        tokens: files.map((f) => f.token),
      });
      if (stop.current !== unsubscribe) return;
      reports.forEach((report, i) => (tracker[i].report = report));
      update();
    } catch (e) {
      unsubscribe();
      if (stop.current === unsubscribe) stop.current = undefined;
      throw e;
    }
  }
  return { send, results };
}

function BatchResult({ contact, messages, report }: Tracker) {
  const online = useSession((state) => !!state.peers[contact.key]?.online);
  const ok = messages.filter((m) =>
    m.transfer ? m.transfer.stage === "completed" : m.status === "delivered",
  ).length;
  const failed =
    messages.filter((m) =>
      m.transfer
        ? !inProgress(m.transfer) && m.transfer.stage !== "completed"
        : m.status === "timeout",
    ).length + (report?.failures.length ?? 0);
  return (
    <div className="room-row">
      <span className="mini-face">{displayName(contact)[0]}</span>
      <div className="min-w-0 flex-1">
        <strong>{displayName(contact)}</strong>
        <small>{displayEndpoint(contact)}</small>
        {report?.failures[0] && <em>{report.failures[0]}</em>}
      </div>
      <span>
        已送达 {ok} / {(report?.sent ?? 0) + (report?.failures.length ?? 0)}
        {failed > 0 && <em>失败或未确认 {failed}</em>}
        {!online && <em>已离线</em>}
      </span>
    </div>
  );
}

export function BatchResults({ results }: { results: Tracker[] }) {
  return (
    <div className="room-list">
      {results.map((item) => (
        <BatchResult key={item.contact.key} {...item} />
      ))}
    </div>
  );
}
