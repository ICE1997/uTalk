// Shortcut labels and desktop wording follow the host OS. Handlers already
// accept both Ctrl and ⌘, so only the displayed text differs.
export const isMac =
  typeof navigator !== "undefined" &&
  /Mac|iPhone|iPad/.test(navigator.platform || navigator.userAgent);

/** The primary shortcut modifier as shown to the user. */
export const mod = isMac ? "⌘" : "Ctrl";

/** Where the background icon lives: the Windows tray or the macOS menu bar. */
export const tray = isMac ? "菜单栏" : "托盘";

// Platform-specific type and window chrome key off this attribute.
if (typeof document !== "undefined")
  document.documentElement.dataset.platform = isMac ? "mac" : "win";
