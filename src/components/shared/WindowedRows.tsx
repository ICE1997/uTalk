import { useCallback, type ReactNode } from "react";
import { useVirtualizer } from "@tanstack/react-virtual";

type List<T> = {
  rows: T[];
  getKey: (row: T) => string;
  estimate: (row: T) => number;
  viewport: HTMLElement | null;
  render: (row: T) => ReactNode;
};

// Keep ordinary lists in normal document flow. For large lists, measure the
// mounted rows so a font, density or pane-width change needs no fixed heights.
export function WindowedRows<T>(props: List<T>) {
  if (props.rows.length <= 160) return props.rows.map(props.render);
  return <VirtualRows {...props} />;
}

function VirtualRows<T>({ rows, getKey, estimate, viewport, render }: List<T>) {
  const getItemKey = useCallback(
    (i: number) => getKey(rows[i]),
    [getKey, rows],
  );
  const list = useVirtualizer({
    count: rows.length,
    getScrollElement: () => viewport,
    estimateSize: (i) => estimate(rows[i]),
    getItemKey,
    overscan: 6,
    useFlushSync: false,
  });
  return (
    <div className="contact-window" style={{ height: list.getTotalSize() }}>
      {list.getVirtualItems().map((item) => (
        <div
          className="contact-slot"
          key={item.key}
          data-index={item.index}
          ref={list.measureElement}
          style={{ transform: "translateY(" + item.start + "px)" }}
          onKeyDown={(e) => {
            if (e.altKey || e.ctrlKey || e.metaKey) return;
            const index =
              e.key === "ArrowDown"
                ? item.index + 1
                : e.key === "ArrowUp"
                  ? item.index - 1
                  : e.key === "Home"
                    ? 0
                    : e.key === "End"
                      ? rows.length - 1
                      : -1;
            if (index < 0 || index >= rows.length) return;
            e.preventDefault();
            list.scrollToIndex(index, { align: "auto" });
            requestAnimationFrame(() =>
              viewport
                ?.querySelector<HTMLButtonElement>(
                  '[data-index="' + index + '"] button',
                )
                ?.focus({ preventScroll: true }),
            );
          }}
        >
          {render(rows[item.index])}
        </div>
      ))}
    </div>
  );
}
