import { lazy, type ComponentProps, type ComponentType } from "react";

// React 19 holds a suspended view for up to 300ms once its fallback has
// shown, so each first open of a code-split dialog or page felt slow.
// Split modules are fetched while idle after startup; once loaded, the
// component renders directly and never suspends.
const queue: (() => Promise<unknown>)[] = [];
let started = false;

export function preloadable<T extends ComponentType<any>>(
  load: () => Promise<T>,
) {
  let ready: T | null = null;
  let pending: Promise<T> | null = null;
  const fetch = () =>
    (pending ??= load().then((c) => {
      ready = c;
      return c;
    }));
  const Lazy = lazy(async () => ({ default: await fetch() }));
  queue.push(fetch);
  if (started) schedule();
  function Preloaded(props: ComponentProps<T>) {
    const C = (ready ?? Lazy) as ComponentType<ComponentProps<T>>;
    return <C {...props} />;
  }
  return Preloaded;
}

function schedule() {
  const idle =
    window.requestIdleCallback ?? ((run: () => void) => setTimeout(run, 200));
  idle(() => {
    const next = queue.shift();
    if (!next) return;
    void next()
      .catch(() => {})
      .finally(schedule);
  });
}

/** Called once the first screen has painted. */
export function preloadSplitModules() {
  if (started) return;
  started = true;
  schedule();
}
