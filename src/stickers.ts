import { invoke } from "@tauri-apps/api/core";
import { create } from "zustand";
const key = "utalk.stickers";
function read() {
  try {
    const items = JSON.parse(localStorage.getItem(key) || "[]");
    return Array.isArray(items)
      ? items.filter(
          (s): s is string =>
            typeof s === "string" && s.startsWith("data:image/png;base64,"),
        )
      : [];
  } catch {
    return [];
  }
}
export const useStickers = create<{
  items: string[];
  save: (items: string[]) => void;
}>((set) => ({
  items: read(),
  save(items) {
    if (items.length > 24 || JSON.stringify(items).length > 2_000_000)
      throw Error("自定义表情已满，请先移除部分图片");
    localStorage.setItem(key, JSON.stringify(items));
    set({ items });
  },
}));
export async function favoriteImage(uid: string) {
  const img = new Image();
  img.src = await invoke<string>("preview", { uid });
  await img.decode();
  const ratio = Math.min(1, 160 / Math.max(img.width, img.height));
  const canvas = document.createElement("canvas");
  canvas.width = Math.max(1, Math.round(img.width * ratio));
  canvas.height = Math.max(1, Math.round(img.height * ratio));
  const ctx = canvas.getContext("2d");
  if (!ctx) throw Error("无法处理图片");
  ctx.drawImage(img, 0, 0, canvas.width, canvas.height);
  const url = canvas.toDataURL("image/png");
  const { items, save } = useStickers.getState();
  save([url, ...items.filter((x) => x !== url)]);
}
