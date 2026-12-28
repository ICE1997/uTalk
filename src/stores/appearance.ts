import { create } from "zustand";

export const themes = {
  system: "跟随系统",
  light: "浅色",
  dark: "深色",
} as const;
export type Appearance = {
  theme: keyof typeof themes;
  font: number;
  compact: boolean;
  width: number;
};
export const defaults: Appearance = {
  theme: "system",
  font: 14,
  compact: false,
  width: 300,
};
const key = "utalk.appearance.v1";
const orderKey = "utalk.pins.v1";
const rosterKey = "utalk.roster.v1";
function stored(name: string) {
  try {
    return JSON.parse(localStorage.getItem(name) ?? "null");
  } catch {
    return null;
  }
}
function read(): Appearance {
  const v = stored(key);
  return {
    theme: v?.theme === "dark" || v?.theme === "light" ? v.theme : "system",
    font: [14, 16, 18, 20].includes(v?.font) ? v.font : defaults.font,
    compact: v?.compact === true,
    width:
      Number.isInteger(v?.width) && v.width >= 224 && v.width <= 432
        ? v.width
        : defaults.width,
  };
}
const system = window.matchMedia("(prefers-color-scheme: dark)");
function resolveTheme(theme: Appearance["theme"]) {
  document.documentElement.classList.toggle(
    "dark",
    theme === "dark" || (theme === "system" && system.matches),
  );
}
function apply(a: Appearance) {
  resolveTheme(a.theme);
  const root = document.documentElement;
  root.dataset.theme = a.theme;
  root.dataset.density = a.compact ? "compact" : "standard";
  root.style.setProperty("--message-size", a.font + "px");
  root.style.setProperty("--list-width", a.width + "px");
}
const initial = read();
apply(initial);
const order: unknown = stored(orderKey);
const rosterChoice: unknown = stored(rosterKey);
export const useAppearance = create<{
  value: Appearance;
  pins: string[];
  issue: string;
  update: (patch: Partial<Appearance>) => void;
  reorder: (keys: string[]) => void;
  /** Whether a group's member list stands open beside the chat. */
  roster: boolean;
  showRoster: (open: boolean) => void;
}>((set, get) => {
  function save(name: string, value: unknown) {
    try {
      localStorage.setItem(name, JSON.stringify(value));
      return "";
    } catch {
      return "本机存储不可用，更改仅本次生效。";
    }
  }
  return {
    value: initial,
    issue: "",
    pins: Array.isArray(order)
      ? order.filter((s): s is string => typeof s === "string")
      : [],
    update: (patch) => {
      const value = { ...get().value, ...patch };
      apply(value);
      set({ value, issue: save(key, value) });
    },
    reorder: (pins) => set({ pins, issue: save(orderKey, pins) }),
    // Design: the member list stands open on wide windows until closed.
    roster:
      typeof rosterChoice === "boolean"
        ? rosterChoice
        : window.matchMedia("(min-width: 1200px)").matches,
    showRoster: (roster) => set({ roster, issue: save(rosterKey, roster) }),
  };
});
const followSystem = () => resolveTheme(useAppearance.getState().value.theme);
system.addEventListener("change", followSystem);
if (import.meta.hot)
  import.meta.hot.dispose(() =>
    system.removeEventListener("change", followSystem),
  );
export function avatarTone(name: string) {
  return ((name.codePointAt(0) ?? 0) + 1) % 6;
}
