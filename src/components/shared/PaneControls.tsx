import { useMemo, useRef, useState, type PointerEvent } from "react";
import { defaults, useAppearance } from "@/stores/appearance";

export function ListDivider() {
  const width = useAppearance((s) => s.value.width);
  const update = useAppearance((s) => s.update);
  const [drag, setDrag] = useState<number | null>(null);
  const start = useRef(0);
  const clamp = (n: number) =>
    Math.round(Math.max(224, Math.min(432, window.innerWidth - 460, n)));
  function resize(n: number) {
    update({ width: clamp(n) });
  }
  function cancel() {
    document.documentElement.style.setProperty("--list-width", width + "px");
    setDrag(null);
  }
  return (
    <div
      role="separator"
      aria-orientation="vertical"
      aria-label="调整列表宽度"
      title="拖动或方向键调整，双击还原"
      tabIndex={0}
      aria-valuemin={224}
      aria-valuemax={432}
      aria-valuenow={drag ?? width}
      className="list-divider"
      data-moving={drag !== null}
      onKeyDown={(e) => {
        if (e.key === "ArrowLeft" || e.key === "ArrowRight")
          resize(
            e.currentTarget.parentElement!.offsetWidth +
              (e.key === "ArrowLeft" ? -12 : 12),
          );
        else if (e.key === "Home") resize(224);
        else if (e.key === "End") resize(432);
        else if (e.key === "Enter") update({ width: defaults.width });
        else return;
        e.preventDefault();
      }}
      onDoubleClick={() => update({ width: defaults.width })}
      onPointerDown={(e) => {
        if (!e.isPrimary || e.button !== 0) return;
        e.currentTarget.setPointerCapture(e.pointerId);
        start.current = e.clientX - e.currentTarget.parentElement!.offsetWidth;
        setDrag(width);
      }}
      onPointerMove={(e) => {
        if (!e.currentTarget.hasPointerCapture(e.pointerId)) return;
        const next = clamp(e.clientX - start.current);
        document.documentElement.style.setProperty("--list-width", next + "px");
        setDrag(next);
      }}
      onPointerUp={(e) => {
        if (!e.currentTarget.hasPointerCapture(e.pointerId)) return;
        // The last pointermove may not have rendered yet; read the pointer.
        const next = clamp(e.clientX - start.current);
        if (drag !== null && next !== width) resize(next);
        setDrag(null);
      }}
      onLostPointerCapture={() => {
        if (drag !== null) cancel();
      }}
    />
  );
}

// Native file drops are handled by Tauri. Pointer capture keeps reordering
// independent from the platform's HTML drag-and-drop support.
export function usePinnedRows(keys: string[]) {
  const positions = useMemo(
    () => new Map(keys.map((key, i) => [key, i])),
    [keys],
  );
  const reorder = useAppearance((s) => s.reorder);
  const [target, setTarget] = useState("");
  const start = useRef<number | null>(null);
  const moved = useRef(false);
  function move(from: string, to: string) {
    if (!to || from === to || !keys.includes(from) || !keys.includes(to))
      return;
    const result = keys.filter((key) => key !== from);
    result.splice(keys.indexOf(to), 0, from);
    reorder(result);
  }
  return (key: string) => {
    const index = positions.get(key);
    if (index === undefined || keys.length < 2) return {};
    return {
      "data-pin-index": index,
      "data-drop": target === key,
      title: "拖动排序，或 Alt + ↑ / ↓",
      onKeyDown: (e: React.KeyboardEvent<HTMLButtonElement>) => {
        if (!e.altKey || !["ArrowUp", "ArrowDown"].includes(e.key)) return;
        e.preventDefault();
        move(key, keys[index + (e.key === "ArrowDown" ? 1 : -1)]);
      },
      onPointerDown: (e: PointerEvent<HTMLButtonElement>) => {
        if (e.button !== 0 || !e.isPrimary) return;
        moved.current = false;
        start.current = e.clientY;
        e.currentTarget.setPointerCapture(e.pointerId);
      },
      onPointerMove: (e: PointerEvent<HTMLButtonElement>) => {
        if (
          !e.currentTarget.hasPointerCapture(e.pointerId) ||
          start.current === null
        )
          return;
        if (!moved.current && Math.abs(e.clientY - start.current) < 5) return;
        moved.current = true;
        const row = document
          .elementFromPoint(e.clientX, e.clientY)
          ?.closest<HTMLElement>("[data-pin-index]");
        setTarget(row ? keys[Number(row.dataset.pinIndex)] : "");
      },
      onPointerUp: (e: PointerEvent<HTMLButtonElement>) => {
        if (e.currentTarget.hasPointerCapture(e.pointerId) && moved.current)
          move(key, target);
        setTarget("");
        start.current = null;
      },
      onLostPointerCapture: () => {
        setTarget("");
        start.current = null;
      },
      onClickCapture: (e: React.MouseEvent) => {
        if (moved.current && e.detail) e.stopPropagation();
        moved.current = false;
      },
    };
  };
}
