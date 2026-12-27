import { useEffect, useState } from "react";

export const lastMinute = "9999-12-31T23:59";

// The picker uses local wall time. Keep the original millisecond value if
// the user leaves an existing deadline untouched.
export function localMinute(ms: number | null | undefined) {
  if (ms == null || !Number.isFinite(ms)) return "";
  const date = new Date(ms);
  if (date.getFullYear() > 9999) return lastMinute;
  return new Date(ms - date.getTimezoneOffset() * 60_000)
    .toISOString()
    .slice(0, 16);
}

export function future(ms: number | null | undefined, now: number) {
  return ms != null && ms > now && ms <= 253402300799999;
}

// Repaint an open panel when its next grant expires, without polling the bridge.
export function useExpiryClock(times: (number | null | undefined)[]) {
  const [tick, update] = useState(Date.now);
  const now = Math.max(Date.now(), tick);
  const next = Math.min(
    ...times.filter((t): t is number => t != null && t > now),
  );
  useEffect(() => {
    if (!Number.isFinite(next)) return;
    const timer = setTimeout(
      () => update(Date.now()),
      Math.min(2_147_483_647, Math.max(0, next - Date.now()) + 10),
    );
    return () => clearTimeout(timer);
  }, [next, tick]);
  return now;
}
