import test from "node:test";
import assert from "node:assert/strict";
import { screen, mod } from "../support/screen.mjs";

test("小窗口不溢出", async (t) => {
  const { page, click, shot } = await screen(t);
  for (const [width, height] of [
    [760, 510],
    [390, 844],
  ]) {
    await page.setViewportSize({ width, height });
    // Narrow windows hide the sidebar while a chat is open; ⌘K still works.
    await page.keyboard.press(mod + "+K");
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

test("整个窗口不随滚动移动，只有列表和聊天记录滚动", async (t) => {
  const { page } = await screen(t);
  await page.locator(".layout").waitFor();
  const shifted = await page.evaluate(() => {
    // scrollIntoView and caret-follow scroll every ancestor; none of these may move.
    const roots = [
      document.scrollingElement,
      document.body,
      document.getElementById("root"),
      document.querySelector(".layout"),
      document.querySelector(".layout > main"),
    ];
    document.body.style.paddingBottom = "200px";
    for (const el of roots) if (el) el.scrollTop = 120;
    window.scrollTo(0, 120);
    const moved = roots
      .filter((el) => el && el.scrollTop !== 0)
      .map((el) => el.className || el.tagName);
    if (window.scrollY !== 0) moved.push("window");
    document.body.style.paddingBottom = "";
    return moved;
  });
  assert.deepEqual(shifted, []);
});

test("统一设置六个分类和 MCP 子页共用固定布局，窄屏下只滚动内容", async (t) => {
  const { page, click } = await screen(t);
  await page.evaluate(() => {
    window.mcp.enabled = true;
    window.mcp.clients = [
      { id: "saved", name: "测试客户端", keys: ["a"], days: 7, roots: [] },
    ];
  });
  await click("设置");
  const dialog = page.getByRole("dialog");
  const menu = dialog.getByRole("group", { name: "设置分类" });
  const content = dialog.locator(".preferences-content");
  const button = (name) => dialog.getByRole("button", { name, exact: true });
  const close = button("返回会话");
  const pages = [
    ["个人资料", dialog.getByLabel("显示昵称")],
    ["外观与聊天", button("恢复默认外观")],
    ["桌面与文件", dialog.getByText("接收目录", { exact: true })],
    ["网络与连接", dialog.getByRole("switch", { name: "广播发现" })],
    ["安全与隐私", button("隐私")],
    ["AI 与 MCP", button("新增客户端")],
  ];
  const labels = pages.map(([label]) => label);
  await menu.waitFor();
  await dialog.evaluate(async (el) => {
    await Promise.all(
      el.getAnimations().map((animation) => animation.finished),
    );
  });
  async function frame(label) {
    const selected = menu.getByRole("button", { pressed: true });
    assert.deepEqual(await selected.allTextContents(), [label]);
    assert.deepEqual(await menu.getByRole("button").allTextContents(), labels);
    assert.ok(
      await dialog.evaluate((el) => {
        const box = el.getBoundingClientRect();
        return (
          box.left >= 0 &&
          box.right <= innerWidth &&
          box.top >= 0 &&
          box.bottom <= innerHeight &&
          el.scrollHeight <= el.clientHeight + 1 &&
          [
            el,
            ...el.querySelectorAll(".preferences-menu, .preferences-content"),
          ].every((part) => part.scrollWidth <= part.clientWidth + 1)
        );
      }),
      label + " 超出窗口",
    );
    return Promise.all(
      [dialog, menu, content, close].map((el) => el.boundingBox()),
    );
  }
  for (const [width, height, colorScheme] of [
    [1080, 720, "light"],
    [760, 510, "dark"],
    [360, 640, "light"],
    [360, 640, "dark"],
  ]) {
    await page.setViewportSize({ width, height });
    await page.emulateMedia({ colorScheme });
    await page
      .locator(colorScheme === "dark" ? "html.dark" : "html:not(.dark)")
      .waitFor();
    let base;
    async function check(label, ready) {
      await ready.waitFor();
      assert.equal(await content.evaluate((el) => el.scrollTop), 0, label);
      const bounds = await frame(label);
      base ??= bounds;
      assert.deepEqual(bounds, base, label + " 布局变化");
    }
    for (const [label, ready] of pages) {
      await menu.getByRole("button", { name: label }).click();
      await check(label, ready);
      if (label === "网络与连接" && width === 1080)
        assert.ok(
          await content.evaluate(
            (el) => el.scrollHeight <= el.clientHeight + 1,
          ),
        );
      if (label === "AI 与 MCP") {
        for (const action of ["新增客户端", "编辑授权"]) {
          await click(action);
          await check(label, dialog.getByLabel("客户端名称"));
          const back = button("返回 MCP 设置");
          const before = await back.boundingBox();
          await click("自定义");
          await dialog.locator(".mcp-tools summary").click();
          const offset = await content.evaluate((el) => {
            el.scrollTo({ top: el.scrollHeight, behavior: "instant" });
            return el.scrollTop;
          });
          assert.ok(offset > 0);
          assert.deepEqual(await frame(label), base);
          assert.deepEqual(await back.boundingBox(), before);
          await back.click();
          await check(label, ready);
        }
      }
      if (["网络与连接", "安全与隐私", "AI 与 MCP"].includes(label)) {
        await click("返回设置");
        await check(...pages[2]);
      }
    }
  }
  await close.click();
  await dialog.waitFor({ state: "hidden" });
});

test("外观主题跟随系统、字号与密度重启后保留", async (t) => {
  const { page, click, shot, edit } = await screen(t);
  await page.emulateMedia({ colorScheme: "light" });
  await click("个人设置");
  await click("外观与聊天");
  const dialog = page.getByRole("dialog");
  await dialog
    .getByRole("button", { name: "跟随系统", pressed: true })
    .waitFor();
  await page.emulateMedia({ colorScheme: "dark" });
  await page.locator("html.dark").waitFor();
  await click("深色");
  await page.emulateMedia({ colorScheme: "light" });
  await click("18 px");
  await click("紧凑");
  await shot("theme");
  await click("桌面与文件");
  await dialog.getByText("接收目录", { exact: true }).waitFor();
  assert.equal(
    await dialog.getByRole("button", { name: /断点管理|临时文件/ }).count(),
    0,
  );
  await shot("desktop");
  await page.keyboard.press("Escape");
  await dialog.waitFor({ state: "hidden" });
  await edit.fill("收到，周五下午发。");
  await shot("dark");
  await page.reload({ waitUntil: "networkidle" });
  assert.equal(
    await page.locator('html.dark[data-density="compact"]').count(),
    1,
  );
  await click("开始发现");
  await page.getByText("林清", { exact: true }).first().click();
  await edit.waitFor();
  assert.equal(
    await page
      .locator(".bubble")
      .first()
      .evaluate((e) => getComputedStyle(e).fontSize),
    "18px",
  );
  await page.setViewportSize({ width: 760, height: 510 });
  await shot("dark760");
  await click("文件传输");
  await dialog
    .getByRole("heading", { name: "文件传输", exact: true })
    .waitFor();
  await shot("dark-transfers");
  await page.keyboard.press("Escape");
  await dialog.waitFor({ state: "hidden" });
  await click("设置");
  await click("外观与聊天");
  await page.setViewportSize({ width: 390, height: 680 });
  await shot("theme-narrow");
  assert(
    await dialog.evaluate((e) =>
      [
        e,
        ...e.querySelectorAll(".preferences-content,.preferences-menu"),
      ].every((x) => x.scrollWidth <= x.clientWidth + 1),
    ),
  );
  await click("恢复默认外观");
  await page
    .locator('html[data-theme="system"][data-density="standard"]:not(.dark)')
    .waitFor();
});

test("高 DPI 下的会话栏、快捷操作和窄窗口", async (t) => {
  const { page, click, shot, edit } = await screen(t, 1.5);
  await click("会话");
  await edit.fill("文档收到了，我整理一下。");
  await shot("scaled");
  await page.setViewportSize({ width: 760, height: 510 });
  const divider = page.getByRole("separator", { name: "调整列表宽度" });
  await divider.press("End");
  assert.equal(await page.evaluate(() => window.devicePixelRatio), 1.5);
  await page.locator('.line[data-id="4"]').hover();
  await shot("scaled-min");
  const overflow = await page.evaluate(() =>
    [
      "aside",
      "main",
      ".conversation",
      ".messages",
      ".composer",
      ".compose-toolbar",
    ].flatMap((selector) => {
      const { clientWidth, scrollWidth } = document.querySelector(selector);
      return scrollWidth > clientWidth + 1
        ? [{ selector, clientWidth, scrollWidth }]
        : [];
    }),
  );
  assert.deepEqual(overflow, []);
});

test("下拉框在窄屏和深浅主题可完整展开并用键盘选择", async (t) => {
  const { page, click } = await screen(t);
  await page.evaluate(() => (window.mcp.enabled = true));
  await click("设置");
  await click("AI 与 MCP");
  await click("新增客户端");
  const period = page.getByLabel("授权有效期");
  for (const dark of [false, true]) {
    await page.setViewportSize(
      dark ? { width: 360, height: 560 } : { width: 1080, height: 720 },
    );
    await page.evaluate(
      (d) => document.documentElement.classList.toggle("dark", d),
      dark,
    );
    await period.scrollIntoViewIfNeeded();
    const style = await period.evaluate((el) => {
      const s = getComputedStyle(el);
      return {
        fits:
          el.clientHeight >=
          // WebKit reports "normal" for a native select.
          (parseFloat(s.lineHeight) || parseFloat(s.fontSize) * 1.2) +
            parseFloat(s.paddingTop) +
            parseFloat(s.paddingBottom),
        popup: s.appearance === "base-select",
        contrast: s.color !== s.backgroundColor,
        background: s.backgroundColor,
      };
    });
    assert.ok(style.fits && style.contrast);
    if (!style.popup) continue;
    await period.click();
    const option = period.locator("option[value=week]");
    await option.waitFor();
    const visible = await option.evaluate((el, background) => {
      const rect = el.getBoundingClientRect();
      const s = getComputedStyle(el);
      return (
        rect.left >= 0 &&
        rect.right <= innerWidth &&
        rect.top >= 0 &&
        rect.bottom <= innerHeight &&
        s.backgroundColor === background &&
        s.color !== s.backgroundColor
      );
    }, style.background);
    assert.ok(visible);
    await page.keyboard.press("ArrowDown");
    await page.keyboard.press("Enter");
    assert.equal(await period.inputValue(), dark ? "day" : "hour");
    await period.click();
    await page.keyboard.press("Escape");
    assert.ok(await period.isVisible());
  }
});
