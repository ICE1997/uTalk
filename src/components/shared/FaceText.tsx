import { useEffect, useMemo, useState } from "react";
import { FACE_FALLBACK, splitFaces } from "@/lib/faces";
import { faceImage, loadFaces, useFaces } from "@/stores/faces";

/** One 内网通 face. Unknown digests stay [表情], titled with the digest. */
export function ClassicFace({
  digest,
  large,
}: {
  digest: string;
  large?: boolean;
}) {
  const face = useFaces((s) => s.byDigest.get(digest));
  const [src, setSrc] = useState<{ digest: string; url: string } | null>(null);
  useEffect(() => void loadFaces(), []);
  useEffect(() => {
    if (!face) return;
    let live = true;
    faceImage(digest).then(
      (url) => live && setSrc({ digest, url }),
      () => {},
    );
    return () => {
      live = false;
    };
  }, [face, digest]);
  if (!face)
    return (
      <span className="classic-face-missing" title={"未导入的表情 " + digest}>
        {FACE_FALLBACK}
      </span>
    );
  const label = "[" + face.name + "]";
  return src?.digest === digest ? (
    <img
      className="classic-face"
      data-large={large || undefined}
      src={src.url}
      alt={label}
      title={face.name}
      draggable={false}
    />
  ) : (
    <span className="classic-face-missing" title={face.name}>
      {label}
    </span>
  );
}

/** Text with inline faces. */
export function FaceText({ text, large }: { text: string; large?: boolean }) {
  const parts = useMemo(() => splitFaces(text), [text]);
  if (!parts.some((p) => p.kind === "face")) return text;
  return parts.map((p, i) =>
    p.kind === "text" ? (
      p.text
    ) : (
      <ClassicFace key={i} digest={p.digest} large={large} />
    ),
  );
}
