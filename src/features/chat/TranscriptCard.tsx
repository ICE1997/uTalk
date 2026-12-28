import { useState } from "react";
import { MessagesSquare, ChevronRight } from "lucide-react";
import {
  Dialog,
  DialogHeader,
  DialogTitle,
  DialogContent,
  DialogDescription,
} from "@/components/ui/dialog";
import type { Transcript, RecordPart } from "@/lib/transcript";
export function TranscriptRows({ entries }: { entries: RecordPart[] }) {
  return (
    <div className="record-rows">
      {entries.map((e, i) => (
        <div key={i}>
          <div>
            <strong>{e.author}</strong>
            <time>{e.time}</time>
          </div>
          <p>{e.body}</p>
        </div>
      ))}
    </div>
  );
}
export function TranscriptCard({ data }: { data: Transcript }) {
  const [open, show] = useState(false);
  const title =
    "聊天记录 · " +
    data.entries.length +
    " 条" +
    (data.count > 1 ? "（" + data.part + "/" + data.count + "）" : "");
  return (
    <>
      <button className="transcript-card" onClick={() => show(true)}>
        <strong>
          <MessagesSquare size={16} />
          {title}
        </strong>
        {data.entries.slice(0, 3).map((e, i) => (
          <span key={i} className="truncate">
            {e.author}　{e.body}
          </span>
        ))}
        <small>
          查看记录
          <ChevronRight size={14} />
        </small>
      </button>
      {open && (
        <Dialog open onOpenChange={show}>
          <DialogContent className="action-dialog transcript-detail">
            <DialogHeader>
              <DialogTitle>{title}</DialogTitle>
              <DialogDescription>
                姓名、发送时间和内容由转发人提供。附件请在会话中单独接收。
              </DialogDescription>
            </DialogHeader>
            <TranscriptRows entries={data.entries} />
          </DialogContent>
        </Dialog>
      )}
    </>
  );
}
