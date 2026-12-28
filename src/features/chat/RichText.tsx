import { usePersonal, matching } from "@/stores/personal";
import {
  useRef,
  useEffect,
  useLayoutEffect,
  useImperativeHandle,
  useState,
  type Ref,
} from "react";
import { Editor, Node, type JSONContent } from "@tiptap/core";
import Document from "@tiptap/extension-document";
import Text from "@tiptap/extension-text";
import { closeHistory } from "@tiptap/pm/history";
import { UndoRedo } from "@tiptap/extensions";
import { EditorState, TextSelection } from "@tiptap/pm/state";
import { Fragment, type Node as PMNode } from "@tiptap/pm/model";
import type { Seat } from "@/types/rooms";
import { joined, mention } from "@/features/groups/rooms";
import type { Block, Media } from "@/stores/drafts";
import { composeIntent } from "@/lib/composeIntent";
import { formatSize } from "@/features/transfers/Transfers";

/**
 * Give the editor the caret a chat-opening click asked for. A lazy part of
 * the chat can suspend right after mount, hiding the tree and dropping focus
 * to <body>, so keep retrying for a moment while nobody else holds focus.
 */
function takeCaret(e: Editor, attempt = 0): number {
  if (e.isDestroyed || performance.now() > composeIntent.focus) return 0;
  const held = document.activeElement;
  const idle = !held || held === document.body || held === composeIntent.from;
  if (idle || e.view.hasFocus()) e.view.focus();
  else return (composeIntent.focus = 0);
  if (attempt >= 8) return (composeIntent.focus = 0);
  return window.setTimeout(() => takeCaret(e, attempt + 1), 60 * (attempt + 1));
}

export type EditorControl = {
  insert: (text: string) => void;
  attach: (items: Media[]) => void;
  focus: () => void;
};
type Props = {
  ref: Ref<EditorControl>;
  initial: Block[];
  seat?: Seat;
  locked: boolean;
  ctrl: boolean;
  change: (parts: Block[]) => void;
  submit: () => void;
  placeholder?: string;
  paste: (images: File[], files: boolean) => void;
};
function parts(doc: PMNode) {
  const list: Block[] = [];
  doc.forEach((n) =>
    list.push(n.isText ? { kind: "text", text: n.text! } : n.attrs.media),
  );
  return list;
}
function content(part: Block): JSONContent {
  return part.kind === "text"
    ? { type: "text", text: part.text }
    : { type: "attachment", attrs: { media: part } };
}

// Clipboard HTML never carries local selection tokens or image bytes.
const Attachment = Node.create({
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

type Options = {
  categories?: string[];
  from: number;
  to: number;
  values: string[];
  active: number;
};
function candidates(editor: Editor, seat?: Seat): Options | null {
  if (!editor.isFocused || editor.view.composing) return null;
  const { selection, doc } = editor.state;
  if (!selection.empty) return null;
  const to = selection.from;
  const value = doc.textBetween(Math.max(0, to - 66), to, "", " ");
  const slash = /(?:^|\s)\/([^\s/]{0,48})$/u.exec(value);
  if (slash) {
    const entries = matching(usePersonal.getState().phrases, slash[1]).slice(
      0,
      7,
    );
    if (entries.length)
      return {
        from: to - slash[1].length - 1,
        to,
        active: 0,
        values: entries.map((p) => p.body),
        categories: entries.map((p) => p.category),
      };
  }
  if (!seat) return null;
  const match = /(?:^|[\s，。！？、,!?：:；;（）()])@([^\s@]{0,48})$/u.exec(
    value,
  );
  if (!match) return null;
  const query = match[1].toLowerCase();
  const values = joined(seat)
    .filter(
      (m) =>
        m.id !== seat.me &&
        (m.nick.toLowerCase().includes(query) || m.id.includes(query)),
    )
    .slice(0, 7)
    .map((m) => mention(seat, m));
  return values.length
    ? { from: to - match[1].length - 1, to, values, active: 0 }
    : null;
}
export default function RichText(props: Props) {
  const root = useRef<HTMLDivElement>(null);
  const editor = useRef<Editor | null>(null);
  const latest = useRef(props);
  const [options, display] = useState<Options | null>(null);
  const choices = useRef<Options | null>(null);
  const show = (next: Options | null) => {
    choices.current = next;
    display(next);
  };
  useLayoutEffect(() => {
    latest.current = props;
  });
  useLayoutEffect(() => {
    if (options)
      root.current?.parentElement
        ?.querySelector<HTMLElement>('[aria-selected="true"]')
        ?.scrollIntoView({ block: "nearest" });
  }, [options]);
  function choose(index: number) {
    const e = editor.current;
    const match = choices.current;
    if (!e || !match || !e.isEditable) return;
    e.view.dispatch(
      e.state.tr
        .insertText(
          match.values[index] + (match.categories ? "" : " "),
          match.from,
          match.to,
        )
        .scrollIntoView(),
    );
    e.view.focus();
    show(null);
  }
  useImperativeHandle(
    props.ref,
    () => ({
      focus: () => editor.current?.view.focus(),
      insert(value) {
        const e = editor.current;
        if (!e?.isEditable) return;
        e.view.dispatch(e.state.tr.insertText(value).scrollIntoView());
        e.view.focus();
      },
      attach(items) {
        const e = editor.current;
        if (!e || !items.length) return;
        const { from, to } = e.state.selection;
        const fragment = Fragment.fromArray(
          items.map((media) => e.schema.nodes.attachment.create({ media })),
        );
        const tr = e.state.tr.replaceWith(from, to, fragment);
        e.view.dispatch(
          tr
            .setSelection(TextSelection.create(tr.doc, from + fragment.size))
            .scrollIntoView(),
        );
        e.view.focus();
      },
    }),
    [],
  );
  // A chat opened with the mouse takes the caret straight away.
  useEffect(() => {
    const take = () => {
      if (editor.current) takeCaret(editor.current);
    };
    addEventListener("utalk:compose", take);
    return () => removeEventListener("utalk:compose", take);
  }, []);
  useLayoutEffect(() => {
    const updateOptions = (e: Editor) =>
      show(candidates(e, latest.current.seat));
    const e = new Editor({
      element: root.current!,
      extensions: [
        Document.extend({ content: "inline*", whitespace: "pre" }),
        Text,
        Attachment,
        UndoRedo.configure({ depth: 32 }),
      ],
      content: { type: "doc", content: latest.current.initial.map(content) },
      injectCSS: false,
      enableInputRules: false,
      enablePasteRules: false,
      editorProps: {
        attributes: {
          "aria-label": "输入消息",
          role: "textbox",
          "aria-multiline": "true",
          "aria-placeholder": latest.current.placeholder ?? "输入消息…",
          spellcheck: "false",
        },
        clipboardTextSerializer: (s) =>
          s.content.textBetween(
            0,
            s.content.size,
            "\n",
            (n) => "[" + n.attrs.media.name + "]",
          ),
        handleDOMEvents: {
          // Chromium splits multiline insertText into block DOM mutations.
          // Our schema has only inline content, so preserve the original LF here.
          beforeinput: (view, event) => {
            if (
              !view.editable ||
              event.isComposing ||
              !event.cancelable ||
              event.inputType !== "insertText" ||
              !event.data ||
              !/[\r\n]/.test(event.data)
            )
              return false;
            const range = event.getTargetRanges()[0];
            const from = range
              ? view.posAtDOM(range.startContainer, range.startOffset)
              : view.state.selection.from;
            const to = range
              ? view.posAtDOM(range.endContainer, range.endOffset)
              : view.state.selection.to;
            event.preventDefault();
            const text = event.data.replace(/\r\n?/g, "\n");
            const tr = view.state.tr.insertText(text, from, to);
            view.dispatch(
              tr
                .setSelection(TextSelection.create(tr.doc, from + text.length))
                .scrollIntoView(),
            );
            return true;
          },
          drop: (_view, event) => {
            event.preventDefault();
            return true;
          },
          paste: (view, event) => {
            const data = event.clipboardData;
            if (!data) return false;
            event.preventDefault();
            if (!view.editable) return true;
            const images = Array.from(data.files).filter((f) =>
              f.type.startsWith("image/"),
            );
            // Copied files arrive as "Files"; their paths are read natively.
            const files = data.types.includes("Files");
            if (images.length || files) latest.current.paste(images, files);
            else {
              const text = data.getData("text/plain").replace(/\r\n?/g, "\n");
              if (text)
                view.dispatch(view.state.tr.insertText(text).scrollIntoView());
            }
            return true;
          },
          compositionend: () => {
            requestAnimationFrame(() => {
              if (!e.isDestroyed) updateOptions(e);
            });
            return false;
          },
        },
        handleKeyDown(view, event) {
          if (event.isComposing || event.keyCode === 229 || view.composing)
            return false;
          const opt = choices.current;
          if (opt) {
            if (event.key === "Escape") {
              show(null);
              return true;
            }
            if (event.key === "ArrowDown" || event.key === "ArrowUp") {
              show({
                ...opt,
                active:
                  (opt.active +
                    (event.key === "ArrowUp" ? -1 : 1) +
                    opt.values.length) %
                  opt.values.length,
              });
              return true;
            }
            if (event.key === "Enter" || event.key === "Tab") {
              choose(opt.active);
              return true;
            }
          }
          if (event.key !== "Enter") return false;
          if (
            !event.shiftKey &&
            !event.altKey &&
            (event.ctrlKey || event.metaKey) === latest.current.ctrl
          )
            latest.current.submit();
          else view.dispatch(view.state.tr.insertText("\n").scrollIntoView());
          return true;
        },
      },
      onBlur: () => show(null),
      onUpdate: ({ editor }) => {
        latest.current.change(parts(editor.state.doc));
        updateOptions(editor);
      },
      onSelectionUpdate: ({ editor }) => updateOptions(editor),
    });
    editor.current = e;
    // The click that opened this chat asked for the caret before we existed.
    // The editor may still sit in a suspended (hidden) tree: retry next frame.
    const retry = takeCaret(e);
    return () => {
      clearTimeout(retry);
      editor.current = null;
      e.destroy();
    };
  }, []);
  useLayoutEffect(() => {
    editor.current?.setEditable(!props.locked, false);
  }, [props.locked]);
  // A history clear can discard the draft while the editor remains mounted.
  useLayoutEffect(() => {
    const e = editor.current;
    if (e && !props.initial.length && e.state.doc.content.size) {
      e.view.updateState(
        EditorState.create({ schema: e.schema, plugins: e.state.plugins }),
      );
      show(null);
    }
  }, [props.initial]);
  return (
    <section className="rich-wrap">
      {options && (
        <div
          role="listbox"
          aria-label={options.categories ? "常用语建议" : "提及群成员"}
          className="mention-options"
        >
          {options.values.map((v, i) => (
            <button
              role="option"
              key={v + i}
              aria-selected={i === options.active}
              onMouseDown={(event) => event.preventDefault()}
              onClick={() => choose(i)}
            >
              {options.categories ? (
                <span className="phrase-option">
                  <small>{options.categories[i]}</small>
                  <span className="truncate">{v}</span>
                </span>
              ) : (
                v
              )}
            </button>
          ))}
        </div>
      )}
      <div
        ref={root}
        className="rich-editor"
        data-empty={!props.initial.length}
      />
    </section>
  );
}
