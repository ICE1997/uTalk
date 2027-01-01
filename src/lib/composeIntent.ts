// A click that opens a chat leaves an intent for the composer it mounts:
// put the caret in the editor. It is consumed once.
export const composeIntent = {
  /** Deadline for the caret request; 0 when none is pending. */
  focus: 0,
  /** What held focus when the request was made: the clicked row or button. */
  from: null as Element | null,
};

let release = () => {};

/** Ask the composer for the caret, whether it is about to mount or already is. */
export function requestComposeFocus() {
  release();
  composeIntent.focus = performance.now() + 1000;
  composeIntent.from = document.activeElement;
  // Whatever the user reaches for next ends the request. WebKit drops focus
  // to <body> while a menu item is pressed, and a retry landing then would
  // pull the caret back and close the menu under the click.
  const end = (e: Event) => {
    const target = e.target instanceof Element ? e.target : null;
    if (target?.closest(".ProseMirror")) return;
    if (e.type === "focusin" && target === composeIntent.from) return;
    composeIntent.focus = 0;
    release();
  };
  const timer = setTimeout(() => release(), 1500);
  addEventListener("focusin", end, true);
  addEventListener("pointerdown", end, true);
  release = () => {
    clearTimeout(timer);
    removeEventListener("focusin", end, true);
    removeEventListener("pointerdown", end, true);
    release = () => {};
  };
  requestAnimationFrame(() => dispatchEvent(new Event("utalk:compose")));
}
