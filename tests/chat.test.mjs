// Exercise real React components with an in-memory desktop bridge. No UDP,
// native clipboard, user database or real file picker is involved.
import test, { before, after } from "node:test";
import assert from "node:assert/strict";
import { chromium } from "playwright";
import { createServer } from "vite";
import { join } from "node:path";

let server, browser;
before(async () => {
  server = await createServer({
    server: { port: 0, host: "127.0.0.1", strictPort: false },
    logLevel: "error",
  });
  await server.listen();
  browser = await chromium.launch({
    channel:
      process.env.UTALK_BROWSER ||
      (process.platform === "win32" ? "msedge" : undefined),
  });
});
after(async () => {
  await browser?.close();
  await server?.close();
});

function desktop() {
  window.isTauri = true;
  const peers = {
    a: {
      nick: "林清",
      addr: "192.0.2.11:2425",
      user: "qing",
      host: "pc-a",
      group: "设计",
      charset: "Utf8",
      replies: true,
      clipboard: true,
      client: "IPMsg",
    },
    b: {
      nick: "陈松",
      addr: "192.0.2.12:2425",
      user: "song",
      host: "pc-b",
      group: "研发",
      charset: "Gbk",
      replies: false,
      clipboard: false,
      client: "内网通",
    },
  };
  const at = Date.now() - 900000;
  const msg = (id, text, mine = false) => ({
    id,
    text,
    status: mine ? "delivered" : null,
    at: at + id * 4500,
    packet: String(id),
  });
  const doc = {
    uid: "f1",
    file: { name: "排期.xlsx", size: 20387, image: false },
    stage: "completed",
    done: 20387,
    outgoing: false,
    path: "D:/Files/排期.xlsx",
  };
  const messages = {
    a: [
      msg(1, "明天上午十点开会，可以吗？"),
      msg(2, "可以，我把排期发给你。", true),
      { ...msg(3, "[文件] 排期.xlsx"), transfer: doc },
      msg(4, "周五可以发第一版吗？"),
    ],
    b: [msg(5, "今天先确定评审时间。"), msg(6, "收到", true)],
  };
  const handlers = {};
  const muted = new Set(),
    hidden = new Set();
  const idle = { waiting: "", bound: "", tcp: false };
  const calls = (window.calls = []);
  Object.defineProperty(navigator.clipboard, "writeText", {
    value: async (t) => {
      window.copied = t;
    },
  });
  window.__TAURI_INTERNALS__ = {
    transformCallback: (callback) => callback,
    invoke: async (cmd, args = {}) => {
      calls.push({ cmd, args });
      const { key, change, id, text, filter } = args;
      switch (cmd) {
        case "plugin:event|listen":
          handlers[args.event] = (payload) => args.handler({ payload });
          return 1;
        case "plugin:event|unlisten":
        case "disconnect":
          return;
        case "download_directory":
          return "测试接收目录";
        case "network_info":
          return {
            status: idle,
            prefs: {
              adapter: "",
              broadcast: true,
              manual: [],
              autoConnect: false,
            },
            interfaces: [],
            startup: false,
          };
        case "muted_threads":
          return [...muted];
        case "contact_profiles":
        case "recent_transfers":
          return [];
        case "threads":
          return Object.entries(peers)
            .filter(([k]) => messages[k].length)
            .map(([key, peer]) => ({
              key,
              peer,
              last: messages[key].at(-1),
              unread: 0,
              hidden: hidden.has(key),
            }));
        case "connect":
          for (const [k, peer] of Object.entries(peers))
            handlers["utalk-event"]({ type: "online", peer, key: k });
          return { bound: "127.0.0.1:2425", tcp: true, waiting: "" };
        case "mark_read":
          return 0;
        case "history":
          return {
            messages: messages[key].filter((m) => m.text.includes(args.query)),
            more: false,
          };
        case "around_message":
          return { messages: messages[key], more: false };
        case "can_encode":
          return !/\p{Extended_Pictographic}/u.test(text);
        case "reply_message": {
          const target = messages[key].find((m) => m.id === id);
          const message = {
            ...msg(7, text, true),
            quote: { target: id, excerpt: target.text, mine: !!target.status },
          };
          messages[key].push(message);
          handlers["utalk-event"]({ type: "message", key, message });
          return;
        }
        case "manage_messages":
          if (change.action === "star")
            messages[key].forEach((m) => {
              if (change.ids.includes(m.id)) m.starred = change.value;
            });
          if (change.action === "mute")
            change.value ? muted.add(key) : muted.delete(key);
          if (change.action === "hide") hidden.add(key);
          if (change.action === "clear") messages[key] = [];
          if (change.action === "delete")
            messages[key] = messages[key].filter(
              (m) => !change.ids.includes(m.id),
            );
          return;
        case "search_messages":
          return Object.entries(messages).flatMap(([key, rows]) =>
            rows
              .filter(
                (m) =>
                  (!filter.starred || m.starred) &&
                  (filter.files == null || !!m.transfer === filter.files) &&
                  m.text.includes(filter.query),
              )
              .map((message) => ({ key, message })),
          );
        case "export_chat":
          return { count: 4, path: "D:/临时/聊天记录.html" };
        case "forward_file":
        case "send_message":
        case "reveal":
          return;
        default:
          throw Error("Unexpected command " + cmd);
      }
    },
  };
}

async function screen(t) {
  const page = await browser.newPage({
    viewport: { width: 1080, height: 720 },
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
  await page.addInitScript(desktop);
  await page.goto(server.resolvedUrls.local[0], { waitUntil: "networkidle" });
  const click = (name) =>
    page.getByRole("button", { name, exact: true }).click();
  const entry = (name) =>
    page.getByRole("menuitem", { name, exact: true }).click();
  const menu = async (id) =>
    page.locator('.line[data-id="' + id + '"]').click({ button: "right" });
  const shot = async (name) => {
    if (process.env.UTALK_SHOTS)
      await page.screenshot({
        path: join(process.env.UTALK_SHOTS, "v07-" + name + ".png"),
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
    open,
    shot,
    edit: page.getByLabel("输入消息"),
  };
}

test("草稿跨会话、重载、引用回复定位和 GBK 表情检查", async (t) => {
  const { page, click, entry, menu, open, shot, edit } = await screen(t);
  await edit.fill("可以，周五下午发。");
  await menu(4);
  await shot("menu");
  await entry("引用");
  await page.getByText("陈松", { exact: true }).first().click();
  assert.equal(await edit.inputValue(), "");
  await click("表情");
  await click("😀");
  await page.getByText(/当前文字或引用/).waitFor();
  assert(
    await page.getByRole("button", { name: "发送", exact: true }).isDisabled(),
  );
  await page.reload({ waitUntil: "networkidle" });
  await open();
  assert.equal(await edit.inputValue(), "可以，周五下午发。");
  await page.locator(".reply-draft").waitFor();
  await click("表情");
  await shot("emoji");
  await page.keyboard.press("Escape");
  await click("发送");
  await page.locator(".quoted").waitFor();
  await shot("reply");
  assert.equal(await edit.inputValue(), "");
  await page.locator(".quoted").click();
  await page.locator('.located[data-id="4"]').waitFor();
  await click("回到最新");
  await page.locator(".located").waitFor({ state: "detached" });
});

test("全局文件检索、收藏、定位、复制、多选与转发确认", async (t) => {
  const { page, click, entry, menu, shot } = await screen(t);
  await menu(4);
  await entry("复制");
  assert.equal(
    await page.evaluate(() => window.copied),
    "周五可以发第一版吗？",
  );
  await menu(4);
  await entry("收藏");
  await click("收藏夹");
  await page.locator(".result-row").first().waitFor();
  await page.locator(".result-row button").first().click();
  await page.locator('.located[data-id="4"]').waitFor();
  await page.keyboard.press("Control+k");
  await page.getByRole("searchbox", { name: "全局搜索" }).fill("排期");
  await page.waitForFunction(
    () => document.querySelectorAll(".result-row").length === 2,
  );
  await shot("search");
  await click("文件与图片");
  await page.locator(".result-row button").first().click();
  await page.locator('.located[data-id="3"]').waitFor();
  await menu(3);
  await entry("多选");
  await page.locator('.line[data-id="2"]').click();
  await click("转发");
  await page.getByRole("dialog").getByText("陈松").click();
  assert(
    !(await page.evaluate(() =>
      window.calls.some((c) => c.cmd === "forward_file"),
    )),
  );
  await shot("forward");
  await click("确认转发");
  await page.waitForFunction(() =>
    window.calls.some((c) => c.cmd === "forward_file"),
  );
  assert.deepEqual(
    await page.evaluate(() =>
      window.calls
        .filter((c) => ["send_message", "forward_file"].includes(c.cmd))
        .map((c) => c.cmd),
    ),
    ["send_message", "forward_file"],
  );
});

test("导出、免打扰、删除确认与移除会话", async (t) => {
  const { page, click, entry, menu } = await screen(t);
  await click("会话设置");
  await entry("消息免打扰");
  await page.locator('header [aria-label="消息免打扰"]').waitFor();
  await click("会话设置");
  await entry("导出聊天记录");
  await click("HTML 网页");
  await click("选择保存位置");
  await page.getByText(/已导出 4 条/).waitFor();
  await click("完成");
  await click("会话设置");
  await entry("清空聊天记录");
  await click("取消");
  assert.equal(await page.locator(".line").count(), 4);
  await menu(2);
  await entry("删除");
  await click("确认删除");
  await page.waitForFunction(
    () => document.querySelectorAll(".line").length === 3,
  );
  await click("会话设置");
  await entry("移除会话");
  await click("确认移除");
  await click("会话");
  await page.getByText("林清", { exact: true }).waitFor({ state: "hidden" });
  await click("联系人");
  await page.getByText("林清", { exact: true }).click();
  await page.waitForFunction(
    () => document.querySelectorAll(".line").length === 3,
  );
  await click("会话设置");
  await entry("清空聊天记录");
  await click("确认清空");
  await page.getByText("发送第一条消息").waitFor();
});

test("小窗口不溢出", async (t) => {
  const { page, click, shot } = await screen(t);
  for (const [width, height] of [
    [760, 510],
    [390, 844],
  ]) {
    await page.setViewportSize({ width, height });
    await click("全局搜索");
    await page.getByRole("searchbox", { name: "全局搜索" }).fill("周五");
    await page.locator(".result-row").waitFor();
    await shot("small" + width);
    assert(
      await page.evaluate(() =>
        [
          document.body,
          document.querySelector(".conversation"),
          document.querySelector('[role="dialog"]'),
        ].every((e) => e.scrollWidth <= e.clientWidth + 1),
      ),
    );
    await page.keyboard.press("Escape");
    await page.getByRole("dialog").waitFor({ state: "hidden" });
  }
});
