import { useRef } from "react";

// Release focus before the outer dialog is hidden from assistive technology.
// Use the saved control as the nested dialog's return target.
export function useDialogFocus() {
  const opener = useRef<HTMLElement | null>(null);
  function release() {
    const current = document.activeElement;
    opener.current =
      current instanceof HTMLElement && current !== document.body
        ? current
        : null;
    opener.current?.blur();
  }
  return { opener, release };
}
