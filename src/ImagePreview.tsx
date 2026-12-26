import { useCallback, useEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import {
  ImageIcon,
  ChevronLeft,
  ChevronRight,
  ZoomIn,
  ZoomOut,
  RotateCw,
  Copy,
  Save,
  Scan,
} from "lucide-react";
import { Button } from "@/components/ui/button";
import {
  Dialog,
  DialogContent,
  DialogHeader,
  DialogDescription,
  DialogTitle,
} from "@/components/ui/dialog";
import type { Transfer } from "./session";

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
  const adjust = useCallback(
    (factor: number) => {
      setZoom((value) =>
        Math.max(fit / 4, Math.min(12, (value ?? fit) * factor)),
      );
    },
    [fit],
  );
  const viewport = useRef<HTMLDivElement>(null);
  const drag = useRef<{ id: number; x: number; y: number } | null>(null);
  useEffect(() => {
    const el = viewport.current;
    if (!el) return;
    const wheel = (e: WheelEvent) => {
      if (!e.deltaY) return;
      e.preventDefault();
      adjust(e.deltaY < 0 ? 1.25 : 0.8);
    };
    el.addEventListener("wheel", wheel, { passive: false });
    return () => el.removeEventListener("wheel", wheel);
  }, [adjust]);
  const picture = useRef<HTMLImageElement>(null);
  useEffect(() => {
    let live = true;
    const uid = item.uid;
    if (!initial)
      void invoke<string>("preview", { uid })
        .then((data) => {
          if (live) setUrl(data);
        })
        .catch((e) => {
          if (live) setError(String(e));
        });
    void invoke<(Transfer | null)[]>("adjacent_images", { uid })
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
  async function action(save: boolean) {
    setNote("");
    try {
      if (save) {
        const path = await invoke<string | null>("save_copy", {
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
        if (e.key === "1") setZoom(1);
        if (e.key === "0") setZoom(null);
        if (e.key === "+" || e.key === "=") adjust(1.25);
        if (e.key === "-") adjust(0.8);
        if (e.key === "ArrowLeft" && previous) navigate(previous);
        if (e.key === "ArrowRight" && next) navigate(next);
      }}
    >
      <DialogHeader className="pr-8 min-w-0">
        <DialogTitle className="sr-only">图片预览</DialogTitle>
        <DialogDescription
          title={item.file.name}
          className="truncate font-medium text-foreground"
        >
          {item.file.name}
        </DialogDescription>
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
            if (e.button !== 0) return;
            e.currentTarget.setPointerCapture(e.pointerId);
            drag.current = {
              id: e.pointerId,
              x: e.clientX + e.currentTarget.scrollLeft,
              y: e.clientY + e.currentTarget.scrollTop,
            };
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
          onDoubleClick={() => setZoom((v) => (v === null ? fit * 2 : null))}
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
          title="上一张"
          disabled={!previous}
          onClick={() => previous && navigate(previous)}
        >
          <ChevronLeft />
        </Button>
        <Button
          variant="outline"
          size="icon"
          aria-label="下一张"
          title="下一张"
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
        <Button
          variant="ghost"
          size="icon-sm"
          aria-label="适应窗口"
          title="适应窗口 (0)"
          onClick={() => setZoom(null)}
        >
          <Scan />
        </Button>
        <Button
          variant="ghost"
          size="icon-sm"
          aria-label="原始大小"
          title="原始大小 (1)"
          disabled={!w || !!error}
          onClick={() => setZoom(1)}
        >
          1:1
        </Button>
        <Button
          variant="ghost"
          size="icon-sm"
          aria-label="旋转"
          title="顺时针旋转"
          onClick={() => setTurn((v) => (v + 1) % 4)}
        >
          <RotateCw />
        </Button>
        <Button
          variant="ghost"
          size="icon-sm"
          aria-label="复制原图"
          title="复制原图"
          disabled={!w || !!error}
          onClick={() => action(false)}
        >
          <Copy />
        </Button>
        <Button
          variant="ghost"
          size="icon-sm"
          aria-label="图片另存为"
          title="另存为原图"
          onClick={() => action(true)}
        >
          <Save />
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
      invoke<string>("preview", { uid: item.uid })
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
