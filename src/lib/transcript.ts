import { flattenFaces } from "@/lib/faces";
import type { Contact, Message } from "@/types/session";

export type RecordPart = { author: string; time: string; body: string };
export type Transcript = { part: number; count: number; entries: RecordPart[] };
const pad = (n: number) => String(n).padStart(2, "0");
function timestamp(ms: number) {
  const d = new Date(ms);
  return (
    [d.getFullYear(), pad(d.getMonth() + 1), pad(d.getDate())].join("-") +
    " " +
    [d.getHours(), d.getMinutes(), d.getSeconds()].map(pad).join(":")
  );
}
export function entry(m: Message, origin: Contact, me: string): RecordPart {
  const name = m.details?.author.nick || (m.status ? me : origin.nick);
  const author = Array.from(
    name.replace(/[\p{Cc}\p{Cf}\s]+/gu, " ").trim() || "成员",
  )
    .slice(0, 64)
    .join("");
  const file = m.transfer?.file;
  return {
    author,
    time: timestamp(m.at),
    body: file
      ? (file.image ? "[图片] " : "[文件] ") + file.name
      : m.text.replace(/\r\n?/g, "\n"),
  };
}
export function heading(part: number, count: number, card: boolean) {
  return (
    "【" + (card ? "uTalk " : "") + "聊天记录 · " + part + "/" + count + "】"
  );
}

// Use legible text as the wire format so older peers can display every line.
// Count JSON escaping as well as UTF-8, keeping room for the transport envelope.
const encoder = new TextEncoder();
const size = (s: string) => encoder.encode(JSON.stringify(s)).length - 2;
const prefix = "\n│ ";
const budget = 3000;
export function pages(entries: RecordPart[]) {
  const result: string[] = [];
  let page = "",
    used = 0;
  function flush() {
    if (page) result.push(page);
    page = "";
    used = 0;
  }
  for (const record of entries) {
    const byline = "\n" + record.author + "　" + record.time + prefix;
    const text = byline + record.body.replaceAll("\n", prefix);
    const bytes = size(text);
    if (used + bytes > budget) flush();
    if (bytes <= budget) {
      page += text;
      used += bytes;
      continue;
    }
    const initial = size(byline);
    page = byline;
    used = initial;
    for (const ch of record.body) {
      const segment = ch === "\n" ? prefix : ch;
      const length = size(segment);
      if (used + length > budget) {
        flush();
        page = byline;
        used = initial;
      }
      page += segment;
      used += length;
    }
  }
  flush();
  return result;
}

export function parseTranscript(text: string): Transcript | null {
  if (!text.startsWith("【uTalk 聊天记录 · ") || text.length > 4096)
    return null;
  const [head, ...lines] = text.split("\n");
  const header = /^【uTalk 聊天记录 · ([1-9]\d{0,2})\/([1-9]\d{0,2})】$/u.exec(
    head,
  );
  if (!header || Number(header[1]) > Number(header[2])) return null;
  const entries: RecordPart[] = [];
  for (let i = 0; i < lines.length;) {
    const byline =
      /^([^\p{Cc}\p{Cf}　]{1,64})　(\d{4}-\d{2}-\d{2} \d{2}:\d{2}:\d{2})$/u.exec(
        lines[i++],
      );
    if (!byline || entries.length >= 20) return null;
    const body: string[] = [];
    while (i < lines.length && (lines[i].startsWith("│ ") || lines[i] === "│"))
      body.push(lines[i++].slice(2));
    if (!body.length) return null;
    entries.push({ author: byline[1], time: byline[2], body: body.join("\n") });
  }
  return entries.length
    ? { part: Number(header[1]), count: Number(header[2]), entries }
    : null;
}

/** One-line preview: a merged forward, card or the plain text sent to
 * 内网通 and IPMsg, reads as one item instead of its raw first line. */
export function preview(text: string) {
  return /^【(uTalk )?聊天记录 · [1-9]\d{0,2}\/[1-9]\d{0,2}】\n/u.test(text)
    ? "[聊天记录]"
    : flattenFaces(text);
}
