import { useState, type ReactNode } from "react";

export function ComposerFrame({
  children,
  focus,
}: {
  children: ReactNode;
  /** Puts the caret in the editor; clicks on the card's empty area use it. */
  focus?: () => void;
}) {
  const [height, resize] = useState(
    () => Number(localStorage.getItem("utalk.composerHeight")) || 0,
  );
  return (
    <footer
      className="composer"
      onMouseDown={(e) => {
        const target = e.target as HTMLElement;
        if (
          !focus ||
          target.closest(
            "button, a, input, select, textarea, label, [contenteditable], [role], .send-options, .emoji-picker, .compose-attachment",
          )
        )
          return;
        e.preventDefault();
        focus();
      }}
      style={
        height
          ? ({ "--composer-height": height + "px" } as React.CSSProperties)
          : undefined
      }
    >
      <button
        className="composer-grip"
        aria-label="调整输入框高度"
        title="上下拖动调整输入框高度，双击恢复自动高度"
        onDoubleClick={() => {
          resize(0);
          localStorage.removeItem("utalk.composerHeight");
        }}
        onPointerDown={(event) => {
          const node = event.currentTarget;
          node.setPointerCapture(event.pointerId);
          const y = event.clientY;
          const h = node
            .parentElement!.querySelector(".rich-editor")!
            .getBoundingClientRect().height;
          node.onpointermove = (e) =>
            resize(
              Math.max(52, Math.min(innerHeight * 0.4, h + y - e.clientY)),
            );
          node.onlostpointercapture = () => {
            node.onpointermove = null;
            localStorage.setItem(
              "utalk.composerHeight",
              String(
                node.parentElement?.querySelector(".rich-editor")
                  ?.clientHeight ?? 0,
              ),
            );
          };
        }}
        onKeyDown={(event) => {
          if (event.key === "ArrowUp" || event.key === "ArrowDown") {
            event.preventDefault();
            resize((v) =>
              Math.max(
                52,
                Math.min(
                  innerHeight * 0.4,
                  (v || 76) + (event.key === "ArrowUp" ? 16 : -16),
                ),
              ),
            );
          }
        }}
      />
      {children}
    </footer>
  );
}
