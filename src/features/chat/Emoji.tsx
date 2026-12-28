import { useEffect, useState, useRef } from "react";
import { useStickers } from "./stickers";
import { Smile, X } from "lucide-react";
import { Button } from "@/components/ui/button";
import { faceToken } from "@/lib/faces";
import { faceImage, loadFaces, useFaces } from "@/stores/faces";
import type { ClassicFace } from "@/types/generated";

const CLASSIC = "内网通";
function FaceButton({
  face,
  choose,
}: {
  face: ClassicFace;
  choose: (face: ClassicFace) => void;
}) {
  const [url, setUrl] = useState("");
  useEffect(() => {
    let live = true;
    faceImage(face.thumb).then(
      (u) => live && setUrl(u),
      () => {},
    );
    return () => {
      live = false;
    };
  }, [face.thumb]);
  return (
    <button
      type="button"
      title={face.name}
      aria-label={face.name}
      onMouseDown={(e) => e.preventDefault()}
      onClick={() => choose(face)}
    >
      {url ? <img src={url} alt="" draggable={false} /> : face.name}
    </button>
  );
}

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
  sticker,
  legacy,
}: {
  insert: (emoji: string) => void;
  legacy: boolean;
  sticker?: (url: string) => void;
}) {
  const [open, setOpen] = useState(false);
  const [category, chooseGroup] = useState("全部");
  const { items, save } = useStickers();
  const [used, setUsed] = useState(recent);
  const ref = useRef<HTMLSpanElement>(null);
  const faces = useFaces((s) => s.faces);
  useEffect(() => void loadFaces(), []);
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
          <div className="emoji-categories">
            {[
              "全部",
              ...(faces.length ? [CLASSIC] : []),
              ...groups.map(([name]) => name),
            ].map((name) => (
              <button
                type="button"
                key={name}
                aria-pressed={name === category}
                onClick={() => chooseGroup(name)}
              >
                {name}
              </button>
            ))}
          </div>
          <div className="emoji-body">
            {category === "全部" && used.length > 0 && (
              <div>
                <strong>最近使用</strong>
                <div>
                  {used.map((icon) => (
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
            )}
            {category === "全部" && sticker && items.length > 0 && (
              <div>
                <strong>自定义表情</strong>
                <div className="sticker-tiles">
                  {items.map((url, i) => (
                    <span key={url}>
                      <button
                        aria-label={"发送自定义表情 " + (i + 1)}
                        onClick={() => {
                          setOpen(false);
                          sticker(url);
                        }}
                      >
                        <img src={url} alt="" />
                      </button>
                      <button
                        aria-label={"移除自定义表情 " + (i + 1)}
                        onClick={() => save(items.filter((s) => s !== url))}
                      >
                        <X />
                      </button>
                    </span>
                  ))}
                </div>
              </div>
            )}
            {(category === "全部" || category === CLASSIC) &&
              faces.length > 0 && (
                <div>
                  <strong>内网通表情</strong>
                  <div className="classic-faces">
                    {faces.map((face) => (
                      <FaceButton
                        key={face.image}
                        face={face}
                        choose={(f) => insert(faceToken(f.image))}
                      />
                    ))}
                  </div>
                </div>
              )}
            {legacy && <p className="hint">对方使用 GBK，建议用兼容符号</p>}
            {(legacy ? [groups[3], ...groups.slice(0, 3)] : groups)
              .filter(([name]) => category === "全部" || name === category)
              .map(([title, list]) => (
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
          </div>
        </section>
      )}
    </span>
  );
}
