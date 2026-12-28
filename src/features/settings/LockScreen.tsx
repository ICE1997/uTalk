import { useEffect, useRef, useState, type ReactNode } from "react";
import { ArrowRight, Delete, ShieldCheck } from "lucide-react";
import { Button } from "@/components/ui/button";
import { checkLock, useSecurity, unlock } from "@/stores/privacy";
export function LockScreen({ children }: { children: ReactNode }) {
  const { info, locked, error } = useSecurity();
  const [pin, setPin] = useState("");
  const [failure, fail] = useState("");
  const [busy, wait] = useState(false);
  const field = useRef<HTMLInputElement>(null);
  useEffect(() => {
    if (locked !== false || !info?.minutes) return;
    let active = false;
    const touch = () => {
      active = true;
    };
    const check = () => {
      void checkLock(active);
      active = false;
    };
    const events = ["pointerdown", "keydown", "wheel", "pointermove"];
    for (const type of events)
      window.addEventListener(type, touch, { passive: true });
    const timer = setInterval(check, 1000);
    window.addEventListener("focus", check);
    document.addEventListener("visibilitychange", check);
    return () => {
      clearInterval(timer);
      window.removeEventListener("focus", check);
      document.removeEventListener("visibilitychange", check);
      for (const type of events) window.removeEventListener(type, touch);
    };
  }, [info?.minutes, locked]);
  if (locked === false) return children;
  // Presses anywhere on the page keep the caret in the hidden field, so
  // typing goes on after a click on the keypad or the background.
  const keep = (e: React.MouseEvent) => {
    if (e.target === field.current) return;
    e.preventDefault();
    field.current?.focus();
  };
  function press(d: string) {
    if (pin.length < 12) setPin(pin + d);
    field.current?.focus();
  }
  async function submit() {
    if (busy || pin.length < 6) return;
    wait(true);
    fail("");
    try {
      await unlock(pin);
    } catch (e) {
      fail(String(e).replace(/^Error:\s*/, ""));
    } finally {
      wait(false);
      setPin("");
    }
  }
  return (
    <main className="lock-page" onMouseDown={locked ? keep : undefined}>
      {locked ? (
        // Design: 锁屏 — dots for the digits typed and a keypad. The PIN is
        // 6 to 12 digits, so the spare key unlocks; typing works too.
        <form
          className="lock-pad"
          aria-label="解锁 uTalk"
          onSubmit={(e) => {
            e.preventDefault();
            void submit();
          }}
        >
          <span className="lock-face" aria-hidden>
            我
          </span>
          <h1>输入 PIN</h1>
          <p role="alert">{failure}</p>
          <input
            ref={field}
            className="lock-field"
            aria-label="应用 PIN"
            autoFocus
            autoComplete="off"
            inputMode="numeric"
            type="password"
            maxLength={12}
            value={pin}
            onChange={(e) => setPin(e.target.value.replace(/\D/g, ""))}
          />
          <div className="lock-dots" aria-hidden>
            {Array.from({ length: Math.max(6, pin.length) }, (_, i) => (
              <i key={i} data-on={i < pin.length} />
            ))}
          </div>
          <div className="lock-keys">
            {["1", "2", "3", "4", "5", "6", "7", "8", "9"].map((d) => (
              <button key={d} type="button" onClick={() => press(d)}>
                {d}
              </button>
            ))}
            <button
              type="submit"
              aria-label="解锁"
              disabled={busy || pin.length < 6}
            >
              <ArrowRight />
            </button>
            <button type="button" onClick={() => press("0")}>
              0
            </button>
            <button
              type="button"
              aria-label="删除"
              onClick={() => setPin(pin.slice(0, -1))}
            >
              <Delete />
            </button>
          </div>
        </form>
      ) : (
        <div>
          <ShieldCheck />
          <h1>{error ? "无法读取安全设置" : "正在打开 uTalk"}</h1>
          {error && (
            <>
              <p role="alert">{error}</p>
              <Button onClick={() => void checkLock()}>重试</Button>
            </>
          )}
        </div>
      )}
    </main>
  );
}
