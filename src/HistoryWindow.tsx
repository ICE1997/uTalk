import { useLayoutEffect, useRef, useState, type ReactElement } from "react";

// Keep actual variable heights for off-screen chunks. A fixed row estimate
// jumps when a page contains a folded post, a gallery or a transfer card.
function HistoryBlock({ children }: { children: ReactElement[] }) {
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
      {height === undefined && children}
    </div>
  );
}

export function windowHistory(rows: ReactElement[]) {
  if (rows.length <= 180) return rows;
  const blocks = [];
  for (let i = 0; i < rows.length; i += 25) {
    const chunk = rows.slice(i, i + 25);
    blocks.push(
      <HistoryBlock key={String(chunk[0].key) + "-" + chunk.at(-1)?.key}>
        {chunk}
      </HistoryBlock>,
    );
  }
  return blocks;
}
