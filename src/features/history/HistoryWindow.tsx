import { useLayoutEffect, useRef, useState, type ReactElement } from "react";
import type { TimelineRow } from "@/features/chat/messageTimeline";

type RenderRow = (row: TimelineRow) => ReactElement;

// Keep actual variable heights for off-screen chunks. A fixed row estimate
// jumps when a page contains a folded post, a gallery or a transfer card.
function HistoryBlock({
  rows,
  render,
}: {
  rows: TimelineRow[];
  render: RenderRow;
}) {
  const ref = useRef<HTMLDivElement>(null);
  const [height, setHeight] = useState<number>();
  useLayoutEffect(() => {
    const node = ref.current!;
    const root = node.closest(".messages");
    if (!root || typeof IntersectionObserver === "undefined") return;
    const observer = new IntersectionObserver(
      ([entry]) => {
        if (entry.isIntersecting) {
          setHeight(undefined);
        } else if (
          !node.contains(document.activeElement) &&
          !node.querySelector('[aria-expanded="true"],.located') &&
          !document.querySelector('[role="dialog"]')
        ) {
          const h = node.getBoundingClientRect().height;
          if (h > 0) setHeight(h);
        }
      },
      { root, rootMargin: "800px 0px" },
    );
    observer.observe(node);
    return () => observer.disconnect();
  }, []);
  return (
    <div className="history-block" ref={ref} style={{ height }}>
      {height === undefined && rows.map(render)}
    </div>
  );
}

export function windowHistory(rows: TimelineRow[], render: RenderRow) {
  if (rows.length <= 180) return rows.map(render);
  const blocks = [];
  for (let i = 0; i < rows.length; i += 25) {
    const chunk = rows.slice(i, i + 25);
    blocks.push(
      <HistoryBlock
        key={chunk[0].messages[0].id + "-" + chunk.at(-1)!.messages[0].id}
        rows={chunk}
        render={render}
      />,
    );
  }
  return blocks;
}
