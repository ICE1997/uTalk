import {
  useRef,
  useEffect,
  useLayoutEffect,
  useImperativeHandle,
  useState,
  type Ref,
} from "react";
import { Editor } from "@tiptap/core";
import Document from "@tiptap/extension-document";
import Text from "@tiptap/extension-text";
import { UndoRedo } from "@tiptap/extensions";
import { EditorState, TextSelection } from "@tiptap/pm/state";
import { Fragment } from "@tiptap/pm/model";
import type { Seat } from "@/types/rooms";
import type { Block, Media } from "@/stores/drafts";
import { composeIntent } from "@/lib/composeIntent";
import {
  Attachment,
  Face,
  content,
  leafText,
  parts,
  textContent,
} from "./editor/attachment";
import { hasFaces } from "@/lib/faces";
import { candidates, type Options } from "./editor/suggestions";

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
        if (hasFaces(value)) e.commands.insertContent(textContent(value));
        else e.view.dispatch(e.state.tr.insertText(value).scrollIntoView());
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
        Face,
        UndoRedo.configure({ depth: 32 }),
      ],
      content: {
        type: "doc",
        content: latest.current.initial.flatMap(content),
      },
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
          s.content.textBetween(0, s.content.size, "\n", leafText),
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
              if (text && hasFaces(text))
                e.commands.insertContent(textContent(text));
              else if (text)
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
      <div className="rich-editor" data-empty={!props.initial.length}>
        {/* A sibling, not ::before on the editable: WebKit draws no caret in an
            empty contenteditable that carries generated content. */}
        {!props.initial.length && (
          <span className="rich-placeholder" aria-hidden="true">
            {props.placeholder ?? "输入消息…"}
          </span>
        )}
        <div ref={root} className="rich-mount" />
      </div>
    </section>
  );
}
