import { useEffect, useState } from "react";
import { windowApi as appWindow } from "@/api/window";
import appIcon from "@/app-icon.svg";

// Windows draws no system frame (tauri.windows.conf.json), so the page
// carries the 32px title bar: app name on the left, caption buttons right.
export function Titlebar() {
  const [maximized, setMaximized] = useState(false);
  useEffect(() => {
    try {
      const win = appWindow;
      // A drag-resize fires many events. Ask at most once per frame and
      // never while a query is still in flight.
      let frame = 0;
      let busy = false;
      let stale = false;
      const query = () => {
        frame = 0;
        if (busy) {
          stale = true;
          return;
        }
        busy = true;
        void win
          .isMaximized()
          .then(
            (v) => setMaximized(!!v),
            () => {},
          )
          .finally(() => {
            busy = false;
            if (stale) {
              stale = false;
              sync();
            }
          });
      };
      const sync = () => {
        frame ||= requestAnimationFrame(query);
      };
      query();
      const stop = win.onResized(sync);
      return () => {
        cancelAnimationFrame(frame);
        void stop.then(
          (f) => f(),
          () => {},
        );
      };
    } catch {
      // The browser test bridge has no window metadata.
    }
  }, []);
  const win = () => appWindow;
  return (
    <div className="titlebar" data-tauri-drag-region>
      <span className="titlebar-name" data-tauri-drag-region>
        <img src={appIcon} alt="" draggable={false} />
        uTalk
      </span>
      <span className="titlebar-caps">
        <button aria-label="最小化" onClick={() => void win().minimize()}>
          <svg viewBox="0 0 10 10" aria-hidden>
            <path d="M0 5h10" />
          </svg>
        </button>
        <button
          aria-label={maximized ? "还原" : "最大化"}
          onClick={() => void win().toggleMaximize()}
        >
          <svg viewBox="0 0 10 10" aria-hidden>
            {maximized ? (
              <path d="M2.5 2.5V1a.5.5 0 0 1 .5-.5h6a.5.5 0 0 1 .5.5v6a.5.5 0 0 1-.5.5H7.5M.5 3.5a1 1 0 0 1 1-1h5a1 1 0 0 1 1 1v5a1 1 0 0 1-1 1h-5a1 1 0 0 1-1-1z" />
            ) : (
              <rect x="0.5" y="0.5" width="9" height="9" rx="1.5" />
            )}
          </svg>
        </button>
        {/* Closing hides to the tray (tray.rs handles CloseRequested). */}
        <button
          className="close"
          aria-label="关闭窗口"
          onClick={() => void win().close()}
        >
          <svg viewBox="0 0 10 10" aria-hidden>
            <path d="M0 0l10 10M10 0 0 10" />
          </svg>
        </button>
      </span>
    </div>
  );
}
