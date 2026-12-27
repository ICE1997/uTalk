export async function pasteImages(edit, count = 2) {
  await edit.evaluate(async (el, count) => {
    const canvas = document.createElement("canvas");
    canvas.width = 110;
    canvas.height = 82;
    const ctx = canvas.getContext("2d");
    const data = new DataTransfer();
    for (let i = 0; i < count; i++) {
      ctx.fillStyle = i ? "#225595" : "#08715d";
      ctx.fillRect(0, 0, 110, 82);
      ctx.fillStyle = "white";
      ctx.font = "bold 22px sans-serif";
      ctx.fillText("QG 0" + (i + 1), 20, 50);
      const blob = await new Promise((r) => canvas.toBlob(r));
      data.items.add(
        new File([blob], "QG" + i + ".png", { type: "image/png" }),
      );
    }
    el.dispatchEvent(
      new ClipboardEvent("paste", {
        clipboardData: data,
        bubbles: true,
        cancelable: true,
      }),
    );
  }, count);
}

export const savedNetworkPrefs = (page) =>
  page.evaluate(
    () =>
      window.calls.findLast((c) => c.cmd === "configure_network").args.prefs,
  );
