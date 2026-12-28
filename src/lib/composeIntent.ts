// A click that opens a chat leaves an intent for the composer it mounts:
// put the caret in the editor. It is consumed once.
export const composeIntent = {
  /** Deadline for the caret request; 0 when none is pending. */
  focus: 0,
  /** What held focus when the request was made: the clicked row or button. */
  from: null as Element | null,
};

/** Ask the composer for the caret, whether it is about to mount or already is. */
export function requestComposeFocus() {
  composeIntent.focus = performance.now() + 1000;
  composeIntent.from = document.activeElement;
  requestAnimationFrame(() => dispatchEvent(new Event("utalk:compose")));
}
