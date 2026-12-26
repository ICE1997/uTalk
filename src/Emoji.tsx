import { useEffect, useState, useRef } from "react";
import { Smile } from "lucide-react";
import { Button } from "@/components/ui/button";

const groups = [
  [
    "常用",
    "😀 😁 😂 🤣 😊 😄 🙂 😅 😍 🥰 😎 🤔 😆 🤭 😴 😥 😢 😭 😱 😮 🙃 😉 🥳 😇",
  ],
  ["手势", "👍 👎 👌 👋 🤝 👏 🙌 🙏 💪 ✌️ 🤞 🫡 ✍️ 👀 📣 💬"],
  ["办公", "✅ ❌ ⏰ 💻 📌 🎯 🚀 🎉 💡 🔥 ❤️ 🌹 🌞 ☕ 🍵 🍰"],
  ["兼容符号", "★ ☆ ◇ ☉ ○ ● ！ ？ √ × ↑ ↓ ← → ※ ◎"],
];
function recent(): string[] {
  try {
    return JSON.parse(localStorage.getItem("utalk.emoji") || "[]");
  } catch {
    return [];
  }
}
export function Emoji({
  insert,
  legacy,
}: {
  insert: (emoji: string) => void;
  legacy: boolean;
}) {
  const [open, setOpen] = useState(false);
  const [used, setUsed] = useState(recent);
  const ref = useRef<HTMLSpanElement>(null);
  useEffect(() => {
    if (!open) return;
    function outside(e: Event) {
      if (!ref.current?.contains(e.target as Node)) setOpen(false);
    }
    function escape(e: KeyboardEvent) {
      if (e.key === "Escape") setOpen(false);
    }
    document.addEventListener("pointerdown", outside);
    document.addEventListener("keydown", escape);
    return () => {
      document.removeEventListener("pointerdown", outside);
      document.removeEventListener("keydown", escape);
    };
  }, [open]);
  function choose(icon: string) {
    const list = [icon, ...used.filter((e) => e !== icon)].slice(0, 8);
    setUsed(list);
    insert(icon);
    try {
      localStorage.setItem("utalk.emoji", JSON.stringify(list));
    } catch {
      /* optional preference */
    }
  }
  return (
    <span className="emoji-tool" ref={ref}>
      <Button
        variant="ghost"
        size="icon"
        title="表情"
        aria-label="表情"
        aria-expanded={open}
        onClick={() => setOpen(!open)}
      >
        <Smile />
      </Button>
      {open && (
        <section className="emoji-picker" aria-label="Emoji 表情">
          {legacy && <p className="hint">对方使用 GBK，建议选择兼容符号。</p>}
          {[
            ...(used.length ? [["最近使用", used.join(" ")]] : []),
            ...(legacy ? [groups[3], ...groups.slice(0, 3)] : groups),
          ].map(([title, list]) => (
            <div key={title}>
              <strong>{title}</strong>
              <div>
                {list.split(" ").map((icon) => (
                  <button
                    key={icon}
                    type="button"
                    onMouseDown={(e) => e.preventDefault()}
                    onClick={() => choose(icon)}
                  >
                    {icon}
                  </button>
                ))}
              </div>
            </div>
          ))}
        </section>
      )}
    </span>
  );
}
