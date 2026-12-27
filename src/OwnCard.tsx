import { Select } from "./components/ui/select";
import { useState } from "react";
import { create } from "zustand";
import { invoke, isTauri } from "@tauri-apps/api/core";
import { UserRound, Camera } from "lucide-react";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
type Card = { avatar: string | null; signature: string; status: number };
// This is the saved local profile only. Never fetch a peer avatar on render.
const usePortrait = create<{ avatar?: string | null }>(() => ({}));
export function loadPortrait() {
  if (!isTauri()) return;
  void invoke<Card>("own_card")
    .then((card) => {
      if (usePortrait.getState().avatar === undefined)
        usePortrait.setState({ avatar: card.avatar });
    })
    .catch(() => {
      /* Keep the fallback initial if the profile is unavailable. */
    });
}
export function Portrait() {
  const avatar = usePortrait((s) => s.avatar);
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
const labels = ["在线", "忙碌", "开会中", "离开"];

async function square(file: File) {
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
export function OwnCard() {
  const [card, setCard] = useState<Card>();
  const [notice, setNotice] = useState("");
  const [busy, setBusy] = useState(false);
  async function change(fn: () => Promise<Card>, saved = false) {
    setBusy(true);
    setNotice("");
    try {
      const value = await fn();
      setCard(value);
      if (saved) {
        usePortrait.setState({ avatar: value.avatar });
        setNotice("名片已保存");
      }
    } catch (e) {
      setNotice(String(e));
    } finally {
      setBusy(false);
    }
  }
  return (
    <details
      className="mt-3 rounded-xl border p-3 text-sm"
      onToggle={(e) => {
        if (e.currentTarget.open && !card && !busy)
          void change(() => invoke<Card>("own_card"));
      }}
    >
      <summary className="cursor-pointer font-medium">我的内网通名片</summary>
      {card && (
        <fieldset disabled={busy} className="mt-3 space-y-3">
          <div className="flex flex-wrap items-center gap-3">
            <div className="flex size-12 shrink-0 items-center justify-center overflow-hidden rounded-xl bg-muted">
              {card.avatar ? (
                <img
                  alt="我的头像"
                  src={"data:image/png;base64," + card.avatar}
                />
              ) : (
                <UserRound />
              )}
            </div>
            <label className="cursor-pointer whitespace-nowrap text-primary inline-flex gap-1 items-center focus-within:underline">
              <Camera size={16} />
              更换头像
              <input
                disabled={busy}
                type="file"
                className="sr-only"
                accept="image/png,image/jpeg,image/webp"
                onChange={(e) => {
                  const file = e.target.files?.[0];
                  e.target.value = "";
                  if (file)
                    void change(async () => ({
                      ...card,
                      avatar: await square(file),
                    }));
                }}
              />
            </label>
            {card.avatar && (
              <Button
                variant="ghost"
                size="sm"
                onClick={() => {
                  setNotice("");
                  setCard({ ...card, avatar: null });
                }}
              >
                移除头像
              </Button>
            )}
            <Select
              className="ml-auto flex-1 basis-28"
              aria-label="我的在线状态"
              value={card.status}
              onChange={(e) => {
                setNotice("");
                setCard({ ...card, status: Number(e.target.value) });
              }}
            >
              {labels.map((name, i) => (
                <option key={name} value={i}>
                  {name}
                </option>
              ))}
            </Select>
          </div>
          <Input
            placeholder="写一句签名"
            aria-label="个性签名"
            maxLength={128}
            value={card.signature}
            onChange={(e) => {
              setNotice("");
              setCard({ ...card, signature: e.target.value });
            }}
          />
          <p className="hint">
            保存后向已连接的内网通联系人公开。头像会裁成正方形，状态将在下次上线时沿用。
          </p>
          <Button
            size="sm"
            onClick={() =>
              void change(() => invoke<Card>("own_card", { card }), true)
            }
          >
            保存名片
          </Button>
        </fieldset>
      )}
      {notice && (
        <p className="hint mt-2" role="status">
          {notice}
        </p>
      )}
    </details>
  );
}
