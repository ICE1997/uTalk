import { transferApi } from "@/api/transfers";
import {
  useCallback,
  useEffect,
  useLayoutEffect,
  useRef,
  useState,
} from "react";
import {
  ImageIcon,
  ChevronLeft,
  ChevronRight,
  ZoomIn,
  ZoomOut,
  RotateCw,
  RotateCcw,
  Copy,
  Save,
  FolderOpen,
} from "lucide-react";
import { Button } from "@/components/ui/button";
import {
  Dialog,
  DialogContent,
  DialogHeader,
  DialogDescription,
  DialogTitle,
} from "@/components/ui/dialog";
import type { Transfer } from "@/types/session";

export const isImage = (item: Transfer) =>
  !item.folder &&
  (item.file.image || /\.(png|jpe?g|webp)$/i.test(item.file.name));

async function copyImage(image: HTMLImageElement) {
  const c = document.createElement("canvas");
  c.width = image.naturalWidth;
  c.height = image.naturalHeight;
  const ctx = c.getContext("2d");
  if (!ctx) throw Error("无法复制图片");
  ctx.drawImage(image, 0, 0);
  const blob = new Promise<Blob>((resolve, reject) =>
    c.toBlob(
      (b) => (b ? resolve(b) : reject(Error("无法复制图片"))),
      "image/png",
    ),
  );
  await navigator.clipboard.write([new ClipboardItem({ "image/png": blob })]);
}

function Picture({
  item,
  initial,
  navigate,
}: {
  item: Transfer;
  initial: string;
  navigate: (t: Transfer) => void;
}) {
  const [url, setUrl] = useState(initial);
  const [error, setError] = useState("");
  const [note, setNote] = useState("");
  const [turn, setTurn] = useState(0);
  // null follows the viewport. Explicit magnification stays at its pixel
  // scale on resize and rotation, including 1:1 for wide screenshots.
  const [zoom, setZoom] = useState<number | null>(null);
  const [sides, setSides] = useState<(Transfer | null)[]>([]);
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
  const drag = useRef<{
    id: number;
    x: number;
    y: number;
    left: number;
    top: number;
  } | null>(null);
  useLayoutEffect(() => {
    // Each slide mounts a new viewer. Move focus with it so consecutive arrow
    // keys work without having to click the new image first.
    viewport.current?.focus({ preventScroll: true });
  }, []);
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
  const picture = useRef<HTMLImageElement>(null);
  useEffect(() => {
    let live = true;
    const uid = item.uid;
    if (!initial)
      void transferApi
        .preview({ uid })
        .then((data) => {
          if (live) setUrl(data);
        })
        .catch((e) => {
          if (live) setError(String(e));
        });
    void transferApi
      .adjacent({ uid })
      .then((pair) => {
        if (live) setSides(pair);
      })
      .catch((e) => {
        if (live) setNote(String(e));
      });
    const observer = new ResizeObserver(([entry]) =>
      setBox([entry.contentRect.width, entry.contentRect.height]),
    );
    if (viewport.current) observer.observe(viewport.current);
    return () => {
      live = false;
      observer.disconnect();
    };
  }, [item.uid, initial]);
  const [previous, next] = sides;
  async function action(save: boolean | "reveal") {
    setNote("");
    try {
      if (save === "reveal") {
        await transferApi.reveal({ uid: item.uid });
      } else if (save) {
        const path = await transferApi.saveCopy({
          uid: item.uid,
        });
        if (path) setNote("已另存到 " + path);
      } else if (picture.current) {
        await copyImage(picture.current);
        setNote("已复制原图");
      }
    } catch (e) {
      setNote(String(e));
    }
  }
  return (
    <div
      className="picture-body"
      onKeyDown={(e) => {
        if (e.ctrlKey || e.altKey || e.metaKey) return;
        if (e.key === "ArrowLeft" && previous) navigate(previous);
        else if (e.key === "ArrowRight" && next) navigate(next);
        else if (!w || error) return;
        else if (e.key === "1") reset(1);
        else if (e.key === "0") reset(null);
        else if (e.key === "+" || e.key === "=") adjust(1.25);
        else if (e.key === "-") adjust(0.8);
        else if (e.key.toLowerCase() === "r") rotate(e.shiftKey ? -1 : 1);
        else return;
        e.preventDefault();
      }}
    >
      <DialogHeader className="pr-8 min-w-0">
        <DialogTitle className="sr-only">图片预览</DialogTitle>
        <DialogDescription title={item.file.name} className="picture-heading">
          <span className="truncate font-medium text-foreground">
            {item.file.name}
          </span>
          {!!w && !error && (
            <small>
              {size[0]} × {size[1]}
              {turn ? " · " + turn * 90 + "°" : ""}
            </small>
          )}
        </DialogDescription>
        <div className="picture-actions">
          <Button
            variant="ghost"
            size="icon"
            aria-label="复制原图"
            title="复制原图"
            disabled={!w || !!error}
            onClick={() => action(false)}
          >
            <Copy />
          </Button>
          <Button
            variant="ghost"
            size="icon"
            aria-label="图片另存为"
            title="另存为原图"
            onClick={() => action(true)}
          >
            <Save />
          </Button>
          <Button
            variant="ghost"
            size="icon"
            aria-label="显示文件位置"
            title={item.path || "显示文件位置"}
            onClick={() => action("reveal")}
          >
            <FolderOpen />
          </Button>
        </div>
      </DialogHeader>
      <div className="picture-frame">
        <div
          className="picture-view"
          ref={viewport}
          tabIndex={0}
          aria-label="图片视窗"
          style={{
            cursor: scale > fit ? "grab" : "default",
            touchAction: "none",
          }}
          onPointerDown={(e) => {
            if (e.button !== 0 || !e.isPrimary) return;
            e.currentTarget.setPointerCapture(e.pointerId);
            drag.current = {
              id: e.pointerId,
              x: e.clientX + e.currentTarget.scrollLeft,
              y: e.clientY + e.currentTarget.scrollTop,
              left: e.clientX,
              top: e.clientY,
            };
          }}
          onPointerUp={(e) => {
            const start = drag.current;
            if (
              !start ||
              start.id !== e.pointerId ||
              e.pointerType !== "touch" ||
              scale > fit
            )
              return;
            const dx = e.clientX - start.left;
            if (
              Math.abs(dx) < 52 ||
              Math.abs(dx) < Math.abs(e.clientY - start.top) * 1.5
            )
              return;
            const target = dx < 0 ? next : previous;
            if (target) navigate(target);
          }}
          onPointerMove={(e) => {
            if (drag.current?.id === e.pointerId)
              e.currentTarget.scrollTo(
                drag.current.x - e.clientX,
                drag.current.y - e.clientY,
              );
          }}
          onLostPointerCapture={() => {
            drag.current = null;
          }}
          onDoubleClick={(e) => {
            capture(e);
            setZoom((v) => (v === null ? fit * 2 : null));
          }}
        >
          {error ? (
            <p className="file-error m-auto">{error}</p>
          ) : url ? (
            <div
              className="picture-canvas"
              style={{ width: w * scale, height: h * scale }}
            >
              <img
                ref={picture}
                alt="图片预览"
                src={url}
                draggable={false}
                onLoad={(e) =>
                  setSize([
                    e.currentTarget.naturalWidth,
                    e.currentTarget.naturalHeight,
                  ])
                }
                onError={() => setError("无法解码这张图片")}
                style={{
                  width: size[0] * scale,
                  height: size[1] * scale,
                  transform:
                    "translate(-50%,-50%) rotate(" + turn * 90 + "deg)",
                }}
              />
            </div>
          ) : (
            <span className="m-auto">载入图片…</span>
          )}
        </div>
        <Button
          variant="outline"
          size="icon"
          aria-label="上一张"
          title={previous ? "上一张 (←) · " + previous.file.name : "没有上一张"}
          disabled={!previous}
          onClick={() => previous && navigate(previous)}
        >
          <ChevronLeft />
        </Button>
        <Button
          variant="outline"
          size="icon"
          aria-label="下一张"
          title={next ? "下一张 (→) · " + next.file.name : "没有下一张"}
          disabled={!next}
          onClick={() => next && navigate(next)}
        >
          <ChevronRight />
        </Button>
      </div>
      <div className="picture-tools">
        <Button
          variant="ghost"
          size="icon-sm"
          aria-label="缩小"
          disabled={scale <= fit / 4}
          onClick={() => adjust(0.8)}
        >
          <ZoomOut />
        </Button>
        <span>{Math.round(scale * 100)}%</span>
        <Button
          variant="ghost"
          size="icon-sm"
          aria-label="放大"
          disabled={scale >= 12}
          onClick={() => adjust(1.25)}
        >
          <ZoomIn />
        </Button>
        <i aria-hidden />
        <Button
          variant="ghost"
          size="sm"
          aria-label="适应窗口"
          title="适应窗口 (0)"
          onClick={() => reset(null)}
        >
          适应窗口
        </Button>
        <Button
          variant="ghost"
          size="icon-sm"
          aria-label="原始大小"
          title="原始大小 (1)"
          disabled={!w || !!error}
          onClick={() => reset(1)}
        >
          1:1
        </Button>
        <i aria-hidden />
        <Button
          variant="ghost"
          size="icon-sm"
          aria-label="逆时针旋转"
          title="逆时针旋转 (Shift + R)"
          disabled={!w || !!error}
          onClick={() => rotate(-1)}
        >
          <RotateCcw />
        </Button>
        <Button
          variant="ghost"
          size="icon-sm"
          aria-label="旋转"
          title="顺时针旋转 (R)"
          disabled={!w || !!error}
          onClick={() => rotate(1)}
        >
          <RotateCw />
        </Button>
      </div>
      {note && (
        <p role="status" title={note} className="truncate text-xs text-center">
          {note}
        </p>
      )}
    </div>
  );
}

export function ImagePreview({
  item,
  compact = false,
}: {
  item: Transfer;
  compact?: boolean;
}) {
  const ref = useRef<HTMLButtonElement>(null);
  const [url, setUrl] = useState("");
  const [selected, setSelected] = useState<Transfer | null>(null);
  useEffect(() => {
    let request = 0;
    const observer = new IntersectionObserver(([entry]) => {
      const n = ++request;
      if (!entry.isIntersecting) {
        setUrl("");
        return;
      }
      transferApi
        .preview({ uid: item.uid })
        .then((data) => {
          if (n === request) setUrl(data);
        })
        .catch(() => {
          if (n === request) setUrl("error");
        });
    });
    if (ref.current) observer.observe(ref.current);
    return () => {
      request++;
      observer.disconnect();
    };
  }, [item.uid]);
  const valid = url && url !== "error";
  return (
    <>
      <button
        ref={ref}
        className={compact ? "file-icon thumbnail" : "image-thumb"}
        aria-label="放大图片"
        title={url === "error" ? "预览不可用" : "放大图片"}
        onClick={() => setSelected(item)}
      >
        {valid ? (
          <img src={url} alt={item.file.name} onError={() => setUrl("error")} />
        ) : (
          <ImageIcon />
        )}
      </button>
      <Dialog
        open={!!selected}
        onOpenChange={(open) => {
          if (!open) setSelected(null);
        }}
      >
        {selected && (
          <DialogContent className="picture-dialog">
            <Picture
              key={selected.uid}
              item={selected}
              initial={selected.uid === item.uid && valid ? url : ""}
              navigate={setSelected}
            />
          </DialogContent>
        )}
      </Dialog>
    </>
  );
}
