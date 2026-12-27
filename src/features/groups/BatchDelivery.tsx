import { groupApi } from "@/api/groups";
import { useState, useEffect, useRef } from "react";
import type { Contact, Notice } from "@/types/session";
import {
  useSession,
  watchNotices,
  displayName,
  displayEndpoint,
  peerInfo,
  inProgress,
} from "@/stores/session";
import type { PickedFile } from "@/types/transfers";
import { destination } from "@/lib/recipientDelivery";

type Report = Awaited<ReturnType<typeof groupApi.batch>>[number];
type Tracker = {
  contact: Contact;
  report: Report;
  delivered: number;
  failed: number;
};

// 只有终态能改变送达数。普通单聊和 MCP 的文字回执没有群发项目 ID。
function outcome(event: Notice) {
  if (event.type === "receipt" && event.batch_item)
    return {
      key: event.key,
      uid: event.batch_item,
      delivered: event.delivered,
    };
  if (
    event.type === "transfer" &&
    event.item.outgoing &&
    !inProgress(event.item)
  )
    return {
      key: event.key,
      uid: event.item.uid,
      delivered: event.item.stage === "completed",
    };
}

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
    pictures: string[],
    onlineOnly: boolean,
  ) {
    stop.current?.();
    // 命令返回前只按联系人暂存去重的终态，不保留其他单聊的正文或文件信息。
    const early = new Map(
      recipients.map((p) => [p.key, new Map<string, boolean>()]),
    );
    const pending = new Map<string, Set<string>>();
    const unsubscribe = watchNotices((event) => {
      const result = outcome(event);
      if (!result) return;
      const { key, uid, delivered } = result;
      const buffered = early.get(key);
      if (buffered) {
        if (!buffered.has(uid)) buffered.set(uid, delivered);
        return;
      }
      if (!pending.get(key)?.delete(uid)) return;
      setResults((rows) =>
        rows.map((row) =>
          row.contact.key !== key
            ? row
            : delivered
              ? { ...row, delivered: row.delivered + 1 }
              : { ...row, failed: row.failed + 1 },
        ),
      );
    });
    stop.current = unsubscribe;
    try {
      const reports = await groupApi.batch({
        peers: recipients.map((contact) => peerInfo(contact)),
        text,
        tokens: files.map((f) => f.token),
        options: {
          routes: recipients.map((p) =>
            onlineOnly ? null : destination(p, !!files.length),
          ),
          pictures,
        },
      });
      if (stop.current !== unsubscribe) return;
      // 服务按收件人顺序返回实际提交成功的项目 ID。失败项目没有待收回执。
      const rows = recipients.map((contact, i) => {
        const report = reports[i];
        const outcomes = early.get(contact.key)!;
        const awaiting = new Set(report.submitted);
        pending.set(contact.key, awaiting);
        let delivered = 0;
        let failed = report.failures.length;
        for (const [uid, ok] of outcomes) {
          if (!awaiting.delete(uid)) continue;
          if (ok) delivered++;
          else failed++;
        }
        return { contact, report, delivered, failed };
      });
      early.clear();
      setResults(rows);
    } catch (e) {
      unsubscribe();
      if (stop.current === unsubscribe) stop.current = undefined;
      throw e;
    }
  }
  return { send, results };
}

function BatchResult({ contact, delivered, failed, report }: Tracker) {
  const online = useSession((state) => !!state.peers[contact.key]?.online);
  return (
    <div className="room-row">
      <span className="mini-face">{displayName(contact)[0]}</span>
      <div className="min-w-0 flex-1">
        <strong>{displayName(contact)}</strong>
        <small>{displayEndpoint(contact)}</small>
        {report.failures[0] && <em>{report.failures[0]}</em>}
      </div>
      <span>
        {report.queued ? (
          <>已加入待发 {report.queued} 项</>
        ) : (
          <>
            已送达 {delivered} /{" "}
            {report.submitted.length + report.failures.length}
          </>
        )}
        {failed > 0 && <em>失败或未确认 {failed}</em>}
        {!online && !report.queued && <em>已离线</em>}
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
