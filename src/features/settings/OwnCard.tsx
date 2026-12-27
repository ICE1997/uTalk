import { contactApi } from "@/api/contacts";
import { create } from "zustand";
import { isTauri } from "@tauri-apps/api/core";

export type Card = { avatar: string | null; signature: string; status: number };
// Only saved changes should appear outside the profile editor.
export const useOwnCard = create<{ card?: Card; error?: string }>(() => ({}));

export function loadPortrait() {
  if (!isTauri() || useOwnCard.getState().card) return;
  void contactApi
    .ownCard()
    .then((card) => {
      if (!useOwnCard.getState().card)
        useOwnCard.setState({ card, error: undefined });
    })
    .catch((error) => {
      if (!useOwnCard.getState().card)
        useOwnCard.setState({ error: String(error) });
    });
}

export function Portrait() {
  const avatar = useOwnCard((s) => s.card?.avatar);
  return avatar ? (
    <img
      alt=""
      className="own-portrait"
      src={"data:image/png;base64," + avatar}
    />
  ) : (
    "我"
  );
}

export async function square(file: File) {
  if (
    !file.type.match(/^image\/(png|jpeg|webp)$/) ||
    file.size > 8 * 1024 * 1024
  )
    throw Error("请选择 8 MiB 内的 PNG、JPEG 或 WebP 图片");
  const image = await createImageBitmap(file);
  try {
    const canvas = document.createElement("canvas");
    canvas.width = canvas.height = 160;
    const side = Math.min(image.width, image.height);
    canvas
      .getContext("2d")!
      .drawImage(
        image,
        (image.width - side) / 2,
        (image.height - side) / 2,
        side,
        side,
        0,
        0,
        160,
        160,
      );
    return canvas.toDataURL().split(",")[1];
  } finally {
    image.close();
  }
}
