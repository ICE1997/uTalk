import type { Choice, Media } from "@/stores/drafts";
import { transferApi } from "@/api/transfers";

const IMAGE_LIMIT = 16 * 1024 * 1024;

async function clipboardPng(file: File): Promise<Media> {
  if (file.size > IMAGE_LIMIT) throw Error("粘贴图片不能超过 16 MB");
  const img = await createImageBitmap(file);
  try {
    if (
      img.width > 16384 ||
      img.height > 16384 ||
      img.width * img.height > 32_000_000
    )
      throw Error("图片尺寸过大，请裁剪后重试");
    const c = document.createElement("canvas");
    c.width = img.width;
    c.height = img.height;
    const ctx = c.getContext("2d");
    if (!ctx) throw Error("无法处理剪贴板图片");
    ctx.drawImage(img, 0, 0);
    const blob = await new Promise<Blob>((resolve, reject) =>
      c.toBlob(
        (b) => (b ? resolve(b) : reject(Error("图片转换失败"))),
        "image/png",
      ),
    );
    if (blob.size > IMAGE_LIMIT)
      throw Error("转换后的图片超过 16 MB，请裁剪后重试");
    const url = await new Promise<string>((resolve, reject) => {
      const reader = new FileReader();
      reader.onload = () => resolve(String(reader.result));
      reader.onerror = () => reject(Error("无法读取图片"));
      reader.readAsDataURL(blob);
    });
    return {
      kind: "image",
      name: file.name || "剪贴板图片.png",
      url,
      size: blob.size,
    };
  } finally {
    img.close();
  }
}

export function canPicture(item: Choice) {
  return (
    !item.items &&
    item.size <= IMAGE_LIMIT &&
    /\.(png|jpe?g|webp)$/i.test(item.name)
  );
}

export async function prepareFiles({
  dropToken,
  folder,
  textOnly,
  folders,
}: {
  dropToken?: string;
  folder: boolean;
  textOnly: boolean;
  folders: boolean;
}) {
  const selected = await transferApi.chooseFiles({
    dropToken,
    folder,
  });
  const picked = selected.map<Choice>((file) => ({ ...file, kind: "file" }));
  if (picked.some((file) => file.items) && !folders)
    throw Error("当前会话不支持文件夹传输");
  if (picked.some((file) => !file.items) && textOnly)
    throw Error("当前联系人不支持单文件传输");
  let remaining = 32 * 1024 * 1024;
  for (const file of picked) {
    if (canPicture(file) && file.size <= remaining) {
      try {
        file.url = await transferApi.previewSelection({
          token: file.token,
        });
        remaining -= file.size;
      } catch {
        /* It can still be sent as a file. */
      }
    }
  }
  return picked;
}

export async function prepareImages(images: File[], attachmentCount: number) {
  if (images.length + attachmentCount > 32) throw Error("每批最多 32 个附件");
  const list: Media[] = [];
  let bytes = 0;
  for (const file of images) {
    const img = await clipboardPng(file);
    bytes += img.size;
    if (bytes > 48 * 1024 * 1024) throw Error("粘贴图片合计过大，请分批发送");
    list.push(img);
  }
  return list;
}
