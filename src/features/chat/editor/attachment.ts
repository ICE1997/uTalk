import { Node, type JSONContent } from "@tiptap/core";
import type { Node as PMNode } from "@tiptap/pm/model";
import { closeHistory } from "@tiptap/pm/history";
import type { Block, Media } from "@/stores/drafts";
import { formatSize } from "@/lib/fileSize";
import { canPicture } from "../attachments/attachmentMedia";
import { FACE_FALLBACK, faceToken, splitFaces } from "@/lib/faces";
import { faceImage, faceName } from "@/stores/faces";

/** The draft blocks a document holds, in order. Faces join the text. */
export function parts(doc: PMNode) {
  const list: Block[] = [];
  doc.forEach((n) => {
    const text = n.isText
      ? n.text!
      : n.type.name === "face"
        ? faceToken(n.attrs.digest)
        : null;
    if (text === null) return void list.push(n.attrs.media);
    const last = list.at(-1);
    if (last?.kind === "text")
      list[list.length - 1] = { ...last, text: last.text + text };
    else list.push({ kind: "text", text });
  });
  return list;
}
/** Editor nodes for text that may hold face tokens. */
export function textContent(text: string): JSONContent[] {
  return splitFaces(text).map((p) =>
    p.kind === "text"
      ? { type: "text", text: p.text }
      : { type: "face", attrs: { digest: p.digest } },
  );
}
export function content(part: Block): JSONContent[] {
  return part.kind === "text"
    ? textContent(part.text)
    : [{ type: "attachment", attrs: { media: part } }];
}
/** Plain text for a leaf node, as the clipboard carries it. */
export function leafText(n: PMNode) {
  return n.type.name === "face"
    ? faceToken(n.attrs.digest)
    : "[" + n.attrs.media.name + "]";
}

// A 内网通 built-in face. It joins the text as [表情:<md5>].
export const Face = Node.create({
  name: "face",
  inline: true,
  group: "inline",
  atom: true,
  selectable: true,
  addAttributes: () => ({ digest: { default: "", rendered: false } }),
  renderHTML: ({ node }) => ["span", {}, faceToken(node.attrs.digest)],
  addNodeView() {
    return ({ node }) => {
      const digest: string = node.attrs.digest;
      const name = faceName(digest);
      const dom = document.createElement("span");
      dom.className = "compose-face";
      dom.contentEditable = "false";
      dom.title = name ?? digest;
      dom.textContent = name ? "[" + name + "]" : FACE_FALLBACK;
      if (name)
        faceImage(digest).then(
          (url) => {
            const img = document.createElement("img");
            img.src = url;
            img.alt = "[" + name + "]";
            img.draggable = false;
            dom.replaceChildren(img);
          },
          () => {},
        );
      return { dom, ignoreMutation: () => true };
    };
  },
});

// Lucide file, folder and x, drawn outside React inside the node view.
const svg = (body: string) =>
  `<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">${body}</svg>`;
const FILE_ICON = svg(
  '<path d="M15 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V7Z"/><path d="M14 2v4a2 2 0 0 0 2 2h4"/>',
);
const FOLDER_ICON = svg(
  '<path d="M20 20a2 2 0 0 0 2-2V8a2 2 0 0 0-2-2h-7.9a2 2 0 0 1-1.69-.9L9.6 3.9A2 2 0 0 0 7.93 3H4a2 2 0 0 0-2 2v13a2 2 0 0 0 2 2Z"/>',
);
const CLOSE_ICON = svg('<path d="M18 6 6 18"/><path d="m6 6 12 12"/>');

// Clipboard HTML never carries local selection tokens or image bytes.
export const Attachment = Node.create({
  name: "attachment",
  inline: true,
  group: "inline",
  atom: true,
  selectable: true,
  addAttributes: () => ({ media: { default: null, rendered: false } }),
  renderHTML: ({ node }) => ["span", {}, "[" + node.attrs.media.name + "]"],
  addNodeView() {
    return ({ node, editor, getPos }) => {
      const media: Media = node.attrs.media;
      const controls: HTMLElement[] = [];
      const dom = document.createElement("span");
      dom.className = "compose-attachment";
      dom.contentEditable = "false";
      dom.title = media.name + " · " + formatSize(media.size);
      if (media.url) {
        const img = document.createElement("img");
        img.alt = "待发送图片";
        img.src = media.url;
        img.draggable = false;
        dom.append(img);
        // A chosen image file goes as a file unless switched to a picture.
        if (media.kind === "file" && canPicture(media)) {
          const mode = document.createElement("button");
          mode.type = "button";
          mode.className = "compose-mode";
          mode.textContent = media.picture ? "图片" : "文件";
          mode.title =
            (media.picture ? "改为文件发送 " : "改为图片发送 ") + media.name;
          mode.setAttribute("aria-label", mode.title);
          mode.setAttribute("aria-pressed", String(!!media.picture));
          mode.onmousedown = (e) => e.preventDefault();
          mode.onclick = () => {
            const pos = getPos();
            if (pos === undefined || !editor.isEditable) return;
            const tr = editor.state.tr.setNodeMarkup(pos, undefined, {
              media: { ...media, picture: !media.picture },
            });
            editor.view.dispatch(closeHistory(tr));
            editor.view.focus();
          };
          controls.push(mode);
        }
      } else {
        const folder = media.kind === "file" && !!media.items;
        const icon = document.createElement("span");
        icon.className = "compose-icon";
        icon.innerHTML = folder ? FOLDER_ICON : FILE_ICON;
        const text = document.createElement("span");
        text.className = "compose-text";
        const label = document.createElement("span");
        label.textContent = media.name;
        const info = document.createElement("small");
        info.textContent =
          (folder ? media.items + " 项 · " : "") + formatSize(media.size);
        text.append(label, info);
        dom.append(icon, text);
      }
      // Reordering is by dragging; the only control is remove.
      const actions = document.createElement("button");
      actions.type = "button";
      actions.className = "compose-remove";
      actions.title = "移除 " + media.name;
      actions.setAttribute("aria-label", actions.title);
      actions.innerHTML = CLOSE_ICON;
      actions.onmousedown = (e) => e.preventDefault();
      actions.onclick = () => {
        const pos = getPos();
        if (pos === undefined || !editor.isEditable) return;
        const tr = editor.state.tr.delete(pos, pos + 1);
        editor.view.dispatch(closeHistory(tr).scrollIntoView());
        editor.view.focus();
      };
      controls.push(actions);
      dom.append(...controls);
      // WebView2 forwards OS file drops to Tauri. Use pointer capture for
      // internal moves so a reorder never reimports or duplicates a file.
      let drag:
        | {
            id: number;
            x: number;
            y: number;
            target?: number;
            marker?: HTMLElement;
          }
        | undefined;
      const reset = () => {
        drag?.marker?.remove();
        drag = undefined;
        dom.classList.remove("moving");
      };
      dom.onpointerdown = (e) => {
        if (
          e.button !== 0 ||
          !e.isPrimary ||
          controls.some((c) => c.contains(e.target as HTMLElement)) ||
          !editor.isEditable ||
          editor.view.composing
        )
          return;
        e.preventDefault();
        dom.setPointerCapture(e.pointerId);
        drag = { id: e.pointerId, x: e.clientX, y: e.clientY };
      };
      dom.onpointermove = (e) => {
        if (
          !drag ||
          drag.id !== e.pointerId ||
          (!drag.marker &&
            Math.hypot(e.clientX - drag.x, e.clientY - drag.y) < 5)
        )
          return;
        const view = editor.view;
        const rect = view.dom.getBoundingClientRect();
        const left = e.clientX,
          top = e.clientY;
        const hit =
          left >= rect.left &&
          left <= rect.right &&
          top >= rect.top &&
          top <= rect.bottom
            ? view.posAtCoords({ left, top })
            : null;
        drag.target = undefined;
        if (!hit || !view.state.doc.resolve(hit.pos).parent.inlineContent) {
          drag.marker?.remove();
          return;
        }
        drag.target = hit.pos;
        const caret = view.coordsAtPos(hit.pos);
        const marker = (drag.marker ??= document.createElement("span"));
        marker.className = "compose-drop-marker";
        Object.assign(marker.style, {
          left: caret.left + "px",
          top: caret.top + "px",
          height: Math.max(18, caret.bottom - caret.top) + "px",
        });
        document.body.append(marker);
        dom.classList.add("moving");
      };
      dom.onlostpointercapture = dom.onpointercancel = reset;
      dom.onpointerup = (e) => {
        if (!drag || drag.id !== e.pointerId) return;
        const target = drag.target,
          pos = getPos();
        reset();
        if (
          target === undefined ||
          pos === undefined ||
          target === pos ||
          target === pos + 1 ||
          !editor.isEditable ||
          editor.view.composing
        )
          return;
        const { tr } = editor.state;
        tr.delete(pos, pos + 1);
        tr.insert(tr.mapping.map(target), node);
        editor.view.dispatch(closeHistory(tr));
        editor.view.focus();
      };
      return {
        dom,
        destroy: reset,
        stopEvent: (e) =>
          controls.some((c) => c.contains(e.target as HTMLElement)),
        ignoreMutation: () => true,
      };
    };
  },
});
