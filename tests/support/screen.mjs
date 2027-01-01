// Exercise real React components with an in-memory desktop bridge. No UDP,
// native clipboard, user database or real file picker is involved.
import { before, after } from "node:test";
import assert from "node:assert/strict";
import { chromium, webkit } from "playwright";
import { createServer } from "vite";
import { join } from "node:path";
import { mkdir, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { desktop } from "./desktop.mjs";

// 每个进程只启动一个 Vite 服务和浏览器。每个用例用独立页面和浏览器上下文，结束时一起关闭。
let server, browser;
// Test files run as parallel processes. A shared dependency cache would be
// rebuilt by one server while another serves it (504 Outdated Optimize Dep).
const cacheDir = join(tmpdir(), "utalk-ui-vite-" + process.pid);
before(async () => {
  server = await createServer({
    server: { port: 0, host: "127.0.0.1", strictPort: false },
    cacheDir,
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
  await rm(cacheDir, { recursive: true, force: true });
});

// A failed case leaves its screen behind: a rerun that passes never
// overwrites it, so an intermittent failure can still be read afterwards.
const failures = join(import.meta.dirname, "../../test-results/ui");
async function keepFailure(name, page, errors) {
  const stem = join(
    failures,
    (process.env.UTALK_BROWSER || "chromium") +
      "-" +
      name.replace(/[^\p{L}\p{N}]+/gu, "-").slice(0, 80),
  );
  try {
    await mkdir(failures, { recursive: true });
    await page.screenshot({ path: stem + ".png", animations: "disabled" });
    await writeFile(stem + ".html", await page.content());
    const calls = await page
      .evaluate(() => (window.calls ?? []).slice(-40))
      .catch(() => []);
    await writeFile(
      stem + ".json",
      JSON.stringify({ at: new Date().toISOString(), errors, calls }, null, 2),
    );
    console.error("失败现场：" + stem + ".*");
  } catch (e) {
    console.error("未能保存失败现场：" + e.message);
  }
}

/** The OS the UI renders for: UTALK_PLATFORM, else the host. */
export const isMac =
  (process.env.UTALK_PLATFORM ??
    (process.platform === "darwin" ? "mac" : "windows")) === "mac";
/** The primary shortcut modifier for Playwright key presses. */
export const mod = isMac ? "Meta" : "Control";

// UTALK_PLATFORM=mac|windows renders the UI as on that OS (shortcut labels,
// tray wording, the Windows title bar); a case can also pass { platform }.
export async function screen(
  t,
  scale = 1,
  { platform = process.env.UTALK_PLATFORM, clock = false } = {},
) {
  const page = await browser.newPage({
    viewport: { width: 1080, height: 720 },
    deviceScaleFactor: scale,
    locale: "zh-CN",
  });
  const errors = [];
  page.setDefaultTimeout(4500);
  // A reload waits for the network to settle, which a busy CI runner can
  // take longer than an element to appear.
  page.setDefaultNavigationTimeout(15_000);
  page.on("pageerror", (e) => errors.push(e.message));
  page.on("console", (m) => {
    if (m.type() === "error" || m.type() === "warning") errors.push(m.text());
  });
  t.after(async () => {
    if (!t.passed) await keepFailure(t.name, page, errors);
    await page.close();
    assert.deepEqual(errors, []);
  });
  if (platform) {
    if (!["mac", "windows"].includes(platform))
      throw Error("UTALK_PLATFORM must be mac or windows");
    await page.addInitScript(
      (value) => {
        Object.defineProperty(Navigator.prototype, "platform", {
          get: () => value,
        });
      },
      platform === "mac" ? "MacIntel" : "Win32",
    );
  }
  // Cases that test timers control time with page.clock.
  if (clock) await page.clock.install();
  await page.addInitScript(desktop);
  // A shard's first load compiles the app cold; slower Windows hosts need
  // longer than the 4.5 s interaction timeout for that one navigation.
  await page.goto(server.resolvedUrls.local[0], {
    waitUntil: "networkidle",
    timeout: 30_000,
  });
  assert.ok(page.url().startsWith(server.resolvedUrls.local[0]));
  assert.match(await page.title(), /uTalk/i);
  assert.equal(await page.locator("vite-error-overlay").count(), 0);
  const click = (name) =>
    page.getByRole("button", { name, exact: true }).click();
  const entry = (name) =>
    page.getByRole("menuitem", { name, exact: true }).click();
  // Filters and list actions sit in the tab menu (right-click).
  const listMenu = () =>
    page.locator(".side-tabs-wrap").click({ button: "right" });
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
    await click("开始发现");
    await page.getByText("林清", { exact: true }).first().click();
    await page.getByLabel("输入消息").waitFor();
  };
  await open();
  return {
    page,
    click,
    entry,
    menu,
    listMenu,
    open,
    shot,
    edit: page.getByLabel("输入消息"),
  };
}
