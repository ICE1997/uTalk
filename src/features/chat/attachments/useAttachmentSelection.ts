import { transferApi } from "@/api/transfers";
import { desktopEvents } from "@/api/events";
import { useState, useEffect, useEffectEvent } from "react";
import { isTauri } from "@tauri-apps/api/core";
import type { Media } from "@/stores/drafts";
import { useSession } from "@/stores/session";
import type { Composition } from "./useComposition";
import { prepareFiles, prepareImages } from "./attachmentMedia";

function useFileDrop(
  allowed: boolean,
  blocked: boolean,
  choose: (token: string) => Promise<void>,
) {
  const [hover, setHover] = useState(false);
  type DragInfo = [[number, number] | null, string | null];
  const drag = useEffectEvent(([position, token]: DragInfo) => {
    const target =
      position &&
      document.elementFromPoint(
        position[0] / window.devicePixelRatio,
        position[1] / window.devicePixelRatio,
      );
    const inside =
      !!target?.closest(".conversation") &&
      !blocked &&
      !document.querySelector('[role="dialog"]');
    setHover(inside && !token);
    if (inside && token) void choose(token);
  });
  useEffect(() => {
    if (!allowed || !isTauri()) return;
    let alive = true;
    const stop = desktopEvents.drag(({ payload }) => {
      if (alive) drag(payload);
    });
    return () => {
      alive = false;
      void stop.then((fn) => fn()).catch(() => {});
    };
  }, [allowed]);
  return hover;
}

export function useAttachmentSelection({
  editor,
  contact,
  media,
  busy,
  confirm,
  lock,
  report,
  textOnly,
  folders,
}: Composition["selection"]) {
  const [snipping, setSnipping] = useState(false);
  function add(items: Media[]) {
    const all = [...media, ...items];
    if (all.length > 32) throw Error("每批最多 32 个附件");
    if (all.reduce((n, m) => n + (m.url?.length ?? 0), 0) > 64 * 1024 * 1024)
      throw Error("预览和粘贴图片总量过大，请分批发送");
    editor.current?.attach(items);
  }
  async function prepare(action: () => Promise<Media[]>) {
    if (busy || confirm) return;
    lock(true);
    setSnipping(false);
    report("");
    try {
      add(await action());
    } catch (e) {
      report(String(e));
    } finally {
      lock(false);
    }
  }

  function choose(dropToken?: string, folder = false) {
    return prepare(() =>
      prepareFiles({ dropToken, folder, textOnly, folders }),
    );
  }

  async function paste(images: File[], files: boolean) {
    // Files copied in Finder or Explorer behave like a drop. A screenshot or
    // copied image has no file list and falls through to the pixels.
    const token = files && isTauri() ? await transferApi.pasteFiles() : null;
    if (token) {
      if (textOnly && !folders) {
        report("当前连接仅支持文字，对方未提供文件传输端口。");
        return;
      }
      return choose(token);
    }
    if (!images.length) return;
    if (textOnly) {
      report(
        contact.online
          ? "当前连接仅支持文字，对方未提供文件传输端口。"
          : "离线时不支持粘贴图片。",
      );
      return;
    }

    void prepare(() => prepareImages(images, media.length));
  }
  const hover = useFileDrop(!textOnly || folders, busy || !!confirm, choose);

  async function screenshot() {
    try {
      await transferApi.clip();
      setSnipping(true);
      editor.current?.focus();
    } catch (e) {
      useSession.setState({ error: String(e) });
    }
  }

  function sticker(url: string) {
    void prepare(async () => [
      {
        kind: "image",
        name: "自定义表情.png",
        url,
        size: atob(url.split(",")[1]).length,
      },
    ]);
  }
  return { hover, choose, sticker, paste, snipping, screenshot };
}
