import { useEffect, useState, type ReactNode } from "react";
import { LockKeyhole, ShieldCheck } from "lucide-react";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { checkLock, useSecurity, unlock } from "@/stores/privacy";
export function LockScreen({ children }: { children: ReactNode }) {
  const { info, locked, error } = useSecurity();
  const [pin, setPin] = useState("");
  const [failure, fail] = useState("");
  const [busy, wait] = useState(false);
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
  return (
    <main className="lock-page">
      {locked ? (
        <form
          onSubmit={async (e) => {
            e.preventDefault();
            if (busy) return;
            wait(true);
            fail("");
            try {
              await unlock(pin);
            } catch (e) {
              fail(String(e));
            } finally {
              wait(false);
              setPin("");
            }
          }}
        >
          <LockKeyhole />
          <h1>uTalk 已锁定</h1>
          <p>输入应用 PIN 继续使用</p>
          <Input
            aria-label="应用 PIN"
            autoFocus
            autoComplete="off"
            inputMode="numeric"
            type="password"
            maxLength={12}
            value={pin}
            onChange={(e) => setPin(e.target.value)}
          />
          {failure && <small role="alert">{failure}</small>}
          <Button type="submit" disabled={busy || pin.length < 6}>
            解锁
          </Button>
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
