import {
  useCallback,
  useEffect,
  useLayoutEffect,
  useRef,
  useState,
} from "react";

/**
 * Zoom, rotation and scroll position of the picture viewer. The viewport
 * ref goes on the scrolling element, which holds a `.picture-canvas`.
 */
export function usePictureZoom() {
  const [turn, setTurn] = useState(0);
  // null follows the viewport. Explicit magnification stays at its pixel
  // scale on resize and rotation, including 1:1 for wide screenshots.
  const [zoom, setZoom] = useState<number | null>(null);
  const [box, setBox] = useState([0, 0]);
  const [size, setSize] = useState([0, 0]);
  const [w, h] = turn % 2 === 1 ? [size[1], size[0]] : size;
  const fit =
    w && h && box[0] && box[1] ? Math.min(1, box[0] / w, box[1] / h) : 1;
  const scale = zoom ?? fit;
  const viewport = useRef<HTMLDivElement>(null);
  const anchor = useRef<{
    x: number;
    y: number;
    left: number;
    top: number;
  } | null>(null);
  // Preserve the point under the cursor while zooming and the center of the
  // visible crop when rotating. CSS centers axes smaller than the viewport.
  const capture = useCallback(
    (pointer?: { clientX: number; clientY: number }, direction = 0) => {
      const view = viewport.current;
      const canvas = view?.querySelector(".picture-canvas");
      if (!view || !canvas) return;
      const box = view.getBoundingClientRect();
      const bounds = canvas.getBoundingClientRect();
      if (!bounds.width || !bounds.height) return;
      const left = pointer ? pointer.clientX - box.left : view.clientWidth / 2;
      const top = pointer ? pointer.clientY - box.top : view.clientHeight / 2;
      let x = Math.max(
        0,
        Math.min(1, (box.left + left - bounds.left) / bounds.width),
      );
      let y = Math.max(
        0,
        Math.min(1, (box.top + top - bounds.top) / bounds.height),
      );
      if (direction > 0) [x, y] = [1 - y, x];
      if (direction < 0) [x, y] = [y, 1 - x];
      anchor.current = { x, y, left, top };
    },
    [],
  );
  useLayoutEffect(() => {
    const point = anchor.current;
    anchor.current = null;
    if (point)
      viewport.current?.scrollTo(
        w * scale * point.x - point.left,
        h * scale * point.y - point.top,
      );
  }, [scale, w, h, turn]);
  function rotate(direction: number) {
    capture(undefined, direction);
    setTurn((v) => (v + direction + 4) % 4);
  }
  function reset(value: number | null) {
    capture();
    setZoom(value);
  }
  const adjust = useCallback(
    (factor: number, pointer?: { clientX: number; clientY: number }) => {
      capture(pointer);
      setZoom((value) =>
        Math.max(fit / 4, Math.min(12, (value ?? fit) * factor)),
      );
    },
    [fit, capture],
  );
  useEffect(() => {
    const el = viewport.current;
    if (!el) return;
    const wheel = (e: WheelEvent) => {
      if (!e.deltaY) return;
      e.preventDefault();
      adjust(e.deltaY < 0 ? 1.25 : 0.8, e);
    };
    el.addEventListener("wheel", wheel, { passive: false });
    return () => el.removeEventListener("wheel", wheel);
  }, [adjust]);
  return {
    viewport,
    capture,
    turn,
    zoom,
    setZoom,
    box,
    setBox,
    size,
    setSize,
    w,
    h,
    fit,
    scale,
    rotate,
    reset,
    adjust,
  };
}
