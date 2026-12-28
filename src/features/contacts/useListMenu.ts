import { useEffect, useLayoutEffect, useRef, useState } from "react";

export type MenuAnchor = {
  x: number;
  y: number;
  /** Set when a row was right-clicked: that conversation's actions. */
  key?: string;
};

/** The list's right-click menu: where it opens, focus in, and dismissal. */
export function useListMenu() {
  const [menu, setMenu] = useState<MenuAnchor | null>(null);
  const menuRef = useRef<HTMLDivElement>(null);
  // Where focus returns when the menu is dismissed with Escape.
  const opener = useRef<HTMLElement | null>(null);
  function openMenu(
    from: HTMLElement,
    at?: { x: number; y: number },
    key?: string,
  ) {
    const box = from.getBoundingClientRect();
    opener.current = from;
    setMenu({ ...(at ?? { x: box.left + 16, y: box.bottom - 8 }), key });
  }
  // Focus moves in once per opening; the list re-renders on every presence
  // or draft change and must not pull focus back or close an open select.
  useLayoutEffect(() => {
    const el = menuRef.current;
    if (!menu || !el) return;
    (el.querySelector<HTMLElement>("button:enabled, select") ?? el).focus();
  }, [menu]);
  useEffect(() => {
    if (!menu) return;
    const outside = (e: PointerEvent) => {
      const target = e.target as Node;
      if (!menuRef.current?.contains(target)) setMenu(null);
    };
    const escape = (e: KeyboardEvent) => {
      if (e.key !== "Escape") return;
      e.preventDefault();
      setMenu(null);
      opener.current?.focus();
    };
    document.addEventListener("pointerdown", outside, true);
    document.addEventListener("keydown", escape);
    return () => {
      document.removeEventListener("pointerdown", outside, true);
      document.removeEventListener("keydown", escape);
    };
  }, [menu]);
  return { menu, menuRef, openMenu, closeMenu: () => setMenu(null) };
}
