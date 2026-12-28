import { Node, type JSONContent } from "@tiptap/core";
import { Fragment, type Node as PMNode } from "@tiptap/pm/model";
import { closeHistory } from "@tiptap/pm/history";
import type { Block, Media } from "@/stores/drafts";
import { formatSize } from "@/lib/fileSize";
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
      } else {
        const label = document.createElement("span");
        label.textContent = media.name;
        const info = document.createElement("small");
        info.textContent =
          (media.kind === "file" && media.items
            ? "文件夹 · " + media.items + " 项 · "
            : "文件 · ") + formatSize(media.size);
        dom.append(label, info);
      }
      const actions = document.createElement("span");
      actions.className = "compose-controls";
      const control = (name: string, symbol: string, direction: number) => {
        const button = document.createElement("button");
        button.type = "button";
        button.title = name + " " + media.name;
        button.setAttribute("aria-label", button.title);
        button.textContent = symbol;
        button.onmousedown = (e) => e.preventDefault();
        button.onclick = () => {
          const pos = getPos();
          if (pos === undefined || !editor.isEditable) return;
          const { tr, doc } = editor.state;
          const at = doc.resolve(pos);
          if (!direction) tr.delete(pos, pos + 1);
          else {
            const other =
              direction < 0 ? at.nodeBefore : doc.resolve(pos + 1).nodeAfter;
            if (!other) return;
            const start = direction < 0 ? pos - other.nodeSize : pos;
            tr.replaceWith(
              start,
              start + 1 + other.nodeSize,
              Fragment.fromArray(direction < 0 ? [node, other] : [other, node]),
            );
          }
          editor.view.dispatch(closeHistory(tr).scrollIntoView());
          editor.view.focus();
        };
        actions.append(button);
      };
      control("前移", "←", -1);
      control("后移", "→", 1);
      control("移除", "×", 0);
      dom.append(actions);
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
          actions.contains(e.target as HTMLElement) ||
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
        stopEvent: (e) => actions.contains(e.target as HTMLElement),
        ignoreMutation: () => true,
      };
    };
  },
});
