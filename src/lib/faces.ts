// 内网通 built-in faces travel inside message text as [表情:<md5>]. Rust
// keeps the same format in utalk_domain::faces.
export type FaceSegment =
  { kind: "text"; text: string } | { kind: "face"; digest: string };

const token = /\[表情:([0-9a-f]{32})\]/g;
export const FACE_FALLBACK = "[表情]";

export function faceToken(digest: string) {
  return "[表情:" + digest + "]";
}

export function hasFaces(text: string) {
  return text.includes("[表情:") && new RegExp(token.source).test(text);
}

export function splitFaces(text: string): FaceSegment[] {
  if (!text.includes("[表情:")) return text ? [{ kind: "text", text }] : [];
  const out: FaceSegment[] = [];
  let last = 0;
  for (const match of text.matchAll(token)) {
    if (match.index > last)
      out.push({ kind: "text", text: text.slice(last, match.index) });
    out.push({ kind: "face", digest: match[1] });
    last = match.index + match[0].length;
  }
  if (last < text.length) out.push({ kind: "text", text: text.slice(last) });
  return out;
}

/** Plain text: [名称] when `name` knows the face, otherwise [表情]. */
export function flattenFaces(
  text: string,
  name?: (digest: string) => string | undefined,
) {
  if (!text.includes("[表情:")) return text;
  return text.replace(token, (_, digest: string) => {
    const known = name?.(digest);
    return known ? "[" + known + "]" : FACE_FALLBACK;
  });
}

/** The digest when the whole message is one face. */
export function soleFace(text: string) {
  const parts = splitFaces(text.trim());
  return parts.length === 1 && parts[0].kind === "face"
    ? parts[0].digest
    : null;
}
