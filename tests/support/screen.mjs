// Exercise real React components with an in-memory desktop bridge. No UDP,
// native clipboard, user database or real file picker is involved.
import { before, after } from "node:test";
import assert from "node:assert/strict";
import { chromium, webkit } from "playwright";
import { createServer } from "vite";
import { join } from "node:path";
import { desktop } from "./desktop.mjs";

// 每个进程只启动一个 Vite 服务和浏览器。每个用例用独立页面和浏览器上下文，结束时一起关闭。
let server, browser;
before(async () => {
  server = await createServer({
    server: { port: 0, host: "127.0.0.1", strictPort: false },
    logLevel: "error",
  });
  await server.listen();
  // UTALK_BROWSER=webkit matches the macOS WebView; Edge matches WebView2.
  browser =
    process.env.UTALK_BROWSER === "webkit"
      ? await webkit.launch()
      : await chromium.launch({
          channel:
            process.env.UTALK_BROWSER ||
            (process.platform === "win32" ? "msedge" : undefined),
        });
});
after(async () => {
  await browser?.close();
  await server?.close();
});

// Scenarios start disconnected; `auto` keeps the launch-time discovery.
export async function screen(t, scale = 1, { auto = false } = {}) {
  const page = await browser.newPage({
    viewport: { width: 1080, height: 720 },
    deviceScaleFactor: scale,
    locale: "zh-CN",
  });
  const errors = [];
  page.setDefaultTimeout(4500);
  page.on("pageerror", (e) => errors.push(e.message));
  page.on("console", (m) => {
    if (m.type() === "error" || m.type() === "warning") errors.push(m.text());
  });
  t.after(async () => {
    await page.close();
    assert.deepEqual(errors, []);
  });
  if (!auto)
    await page.addInitScript(() =>
      localStorage.setItem("utalk.autoConnect", "off"),
    );
  await page.addInitScript(desktop);
  await page.goto(server.resolvedUrls.local[0], { waitUntil: "networkidle" });
  assert.ok(page.url().startsWith(server.resolvedUrls.local[0]));
  assert.match(await page.title(), /uTalk/i);
  assert.equal(await page.locator("vite-error-overlay").count(), 0);
  const click = (name) =>
    page.getByRole("button", { name, exact: true }).click();
  const entry = (name) =>
    page.getByRole("menuitem", { name, exact: true }).click();
  const menu = async (id) =>
    page.locator('.line[data-id="' + id + '"]').click({ button: "right" });
  const shot = async (name) => {
    if (process.env.UTALK_SHOTS)
      await page.screenshot({
        path: join(process.env.UTALK_SHOTS, "v022-" + name + ".png"),
        animations: "disabled",
      });
  };
  const open = async () => {
    if (!auto) await click("开始发现");
    await page.getByText("林清", { exact: true }).first().click();
    await page.getByLabel("输入消息").waitFor();
  };
  await open();
  return {
    page,
    click,
    entry,
    menu,
    open,
    shot,
    edit: page.getByLabel("输入消息"),
  };
}
