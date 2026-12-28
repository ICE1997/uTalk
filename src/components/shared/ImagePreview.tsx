import { transferApi } from "@/api/transfers";
import { useEffect, useRef, useState } from "react";
import { ImageIcon } from "lucide-react";
import { Dialog, DialogContent } from "@/components/ui/dialog";
import type { Transfer } from "@/types/session";
import { Picture } from "./PictureViewer";

export const isImage = (item: Transfer) =>
  !item.folder &&
  (item.file.image || /\.(png|jpe?g|webp)$/i.test(item.file.name));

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
