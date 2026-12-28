import test from "node:test";
import assert from "node:assert/strict";
import { screen } from "../support/screen.mjs";
import { pasteImages } from "../support/actions.mjs";

test("单聊断线重连不重建编辑器，保留焦点、选区、附件和撤销记录", async (t) => {
  const { page, edit, click } = await screen(t);
  await edit.fill("甲乙丙丁");
  await edit.press("End");
  await click("选择文件");
  await edit.getByText("排期.xlsx").waitFor();
  await edit.evaluate((el) => {
    window.originalEditor = el;
    el.focus();
    const text = el.firstChild;
    getSelection().setBaseAndExtent(text, 0, text, 2);
  });
  const selection = () =>
    edit.evaluate((el) => ({
      same: window.originalEditor === el,
      focused: document.activeElement === el,
      text: getSelection().toString(),
    }));
  const before = { same: true, focused: true, text: "甲乙" };
  assert.deepEqual(await selection(), before);
  await page.evaluate(() => window.peerOffline());
  await page.locator(".peer-security").getByText(/^离线/).waitFor();
  assert.deepEqual(await selection(), before);
  await page.evaluate(() => window.peerOnline());
  await page
    .locator(".peer-security")
    .getByText(/^IPMsg/)
    .waitFor();
  assert.deepEqual(await selection(), before);
  await page.keyboard.insertText("新的");
  assert.match(await edit.textContent(), /^新的丙丁/);
  await edit.press("ControlOrMeta+z");
  assert.match(await edit.textContent(), /^甲乙丙丁/);
  await edit.getByText("排期.xlsx").waitFor();
  await click("发送");
  await click("确认发送");
  await page.getByRole("dialog").waitFor({ state: "hidden" });
  assert.deepEqual(
    await page.evaluate(() =>
      window.calls
        .filter((c) =>
          ["send_composition", "enqueue_composition"].includes(c.cmd),
        )
        .map((c) => c.cmd),
    ),
    ["send_composition"],
  );
});

test("已经在线提交的图文断线后保留草稿，不自动重复排队", async (t) => {
  const { page, edit, click } = await screen(t);
  await edit.fill("只发一次");
  await edit.press("End");
  await pasteImages(edit, 1);
  await edit.getByAltText("待发送图片").waitFor();
  await page.evaluate(() => (window.pauseComposition = true));
  await click("发送");
  await click("确认发送");
  await page.waitForFunction(() => !!window.releaseComposition);
  await page.evaluate(() => {
    window.peerOffline();
    window.releaseComposition();
  });
  await page
    .getByRole("dialog")
    .getByText(/请核对发送结果/)
    .waitFor();
  await click("返回编辑");
  await edit.getByAltText("待发送图片").waitFor();
  assert.match(await edit.textContent(), /只发一次/);
  assert.deepEqual(
    await page.evaluate(() =>
      window.calls
        .filter((c) =>
          ["send_composition", "enqueue_text", "enqueue_composition"].includes(
            c.cmd,
          ),
        )
        .map((c) => c.cmd),
    ),
    ["send_composition"],
  );
});

test("编辑器拖动附件改变顺序且可以撤销", async (t) => {
  const { page, edit } = await screen(t);
  await pasteImages(edit);
  const pictures = edit.getByAltText("待发送图片");
  await pictures.nth(1).waitFor();
  const first = await pictures.first().boundingBox();
  const last = await edit.locator(".compose-attachment").last().boundingBox();
  await page.mouse.move(first.x + first.width / 2, first.y + first.height / 2);
  await page.mouse.down();
  await page.mouse.move(last.x + last.width + 2, last.y + last.height / 2, {
    steps: 12,
  });
  await page.locator(".compose-drop-marker").waitFor();
  await page.mouse.up();
  const cards = () =>
    edit
      .locator(".compose-attachment")
      .evaluateAll((els) => els.map((e) => e.title.split(" · ")[0]));
  assert.deepEqual(await cards(), ["QG1.png", "QG0.png"]);
  await edit.press("ControlOrMeta+z");
  assert.deepEqual(await cards(), ["QG0.png", "QG1.png"]);
  assert.equal(await page.locator(".compose-drop-marker").count(), 0);
});

test("编辑器图文混排、调整顺序、跨会话和部分提交后重试", async (t) => {
  const { page, click, edit, shot } = await screen(t);
  await edit.fill("请看下面两张图");
  await edit.press("End");
  await pasteImages(edit);
  await page.getByAltText("待发送图片").nth(1).waitFor();
  await edit.press("End");
  await page.keyboard.insertText("这两版你觉得哪版好？");
  await page.getByTitle("前移 QG1.png").click();
  const cards = () =>
    edit
      .locator(".compose-attachment")
      .evaluateAll((els) => els.map((e) => e.title.split(" · ")[0]));
  assert.deepEqual(await cards(), ["QG1.png", "QG0.png"]);
  await page.getByText("陈松", { exact: true }).first().click();
  await page.getByRole("button", { name: "发消息", exact: true }).click();
  assert.deepEqual(await cards(), []);
  await page.getByText("林清", { exact: true }).first().click();
  await page.getByRole("button", { name: "发消息", exact: true }).click();
  await page.getByAltText("待发送图片").nth(1).waitFor();
  assert.deepEqual(await cards(), ["QG1.png", "QG0.png"]);
  assert.doesNotMatch(
    await page.evaluate(() => JSON.stringify(localStorage)),
    /data:image|QG[01]\.png/,
  );
  await shot("rich-editor");
  await page.getByTitle("移除 QG1.png").click();
  assert.deepEqual(await cards(), ["QG0.png"]);
  await edit.press("ControlOrMeta+z");
  assert.deepEqual(await cards(), ["QG1.png", "QG0.png"]);
  await click("发送");
  await page.evaluate(
    () => (window.report = { submitted: 2, error: "模拟中断" }),
  );
  await shot("rich-review");
  await click("确认发送");
  await page.getByText(/剩余内容仍在草稿/).waitFor();
  assert.deepEqual(await cards(), ["QG0.png"]);
  await page.evaluate(() => delete window.report);
  await click("发送");
  await click("确认发送");
  await page.getByRole("dialog").waitFor({ state: "hidden" });
  const attempts = await page.evaluate(() =>
    window.calls
      .filter((c) => c.cmd === "send_composition")
      .map((c) => c.args.draft.parts),
  );
  assert.deepEqual(
    attempts[0].map((p) => p.kind),
    ["text", "image", "image", "text"],
  );
  assert.deepEqual(attempts[1], attempts[0].slice(2));
  assert.equal((await edit.innerText()).trim(), "");
});

test("编辑器快捷键、输入法确认和重启后的附件提示", async (t) => {
  const { page, click, edit, open } = await screen(t);
  await click("发送快捷键");
  await click(`${process.platform === "darwin" ? "⌘" : "Ctrl"} + Enter 发送`);
  await edit.fill("第一行");
  await edit.press("End");
  await edit.press("Enter");
  await page.keyboard.insertText("第二行");
  await edit.dispatchEvent("keydown", {
    key: "Enter",
    ctrlKey: true,
    isComposing: true,
  });
  assert.equal(
    await page.evaluate(
      () => window.calls.filter((c) => c.cmd === "send_message").length,
    ),
    0,
  );
  await edit.press("Control+Enter");
  await page.waitForFunction(() =>
    window.calls.some((c) => c.cmd === "send_message"),
  );
  assert.equal(
    await page.evaluate(
      () => window.calls.find((c) => c.cmd === "send_message").args.text,
    ),
    "第一行\n第二行",
  );
  await edit.fill("明天再发");
  await edit.press("End");
  await pasteImages(edit, 1);
  await page.getByAltText("待发送图片").waitFor();
  await page.reload({ waitUntil: "networkidle" });
  await open();
  await page.getByText(/重新添加 1 个附件/).waitFor();
  assert.equal((await edit.innerText()).trim(), "明天再发");
  assert.equal(await page.getByAltText("待发送图片").count(), 0);
});

test("编辑器长文折叠保留完整复制，连续图片可独立引用", async (t) => {
  const { page, click, shot } = await screen(t);
  const text = "一段长文".repeat(180) + "结尾";
  await page.evaluate((text) => window.receiveText(text), text);
  await click("展开全文");
  await page.getByText(/结尾/).waitFor();
  await click("收起全文");
  const line = page.locator(".line").filter({ hasText: "展开全文" });
  await line.getByLabel("快捷复制").click();
  assert.equal(await page.evaluate(() => window.copied), text);
  await page.evaluate(() => {
    window.imagePost();
    for (let i = 37; i <= 44; i++) window.imagePost(i);
  });
  const gallery = page.locator(".photo-series");
  await gallery.getByLabel("放大图片").nth(1).waitFor();
  assert.equal(await gallery.getByLabel("放大图片").count(), 9);
  assert.equal(
    await gallery.evaluate(
      (el) => getComputedStyle(el).gridTemplateColumns.split(" ").length,
    ),
    3,
  );
  await page.mouse.move(100, 45);
  await shot("nine-images");
  await gallery.locator(".line").last().hover();
  await gallery.getByLabel("引用消息").last().click();
  await page.getByAltText("引用图片").waitFor();
  await shot("photo-series");
});

test("编辑器调整高度时跟随最新消息，上翻历史保留阅读位置", async (t) => {
  const { page, click, edit } = await screen(t);
  await page.evaluate(() => (window.largeHistory = true));
  await page.getByText("陈松", { exact: true }).first().click();
  await page.getByRole("button", { name: "发消息", exact: true }).click();
  await page.getByText("林清", { exact: true }).first().click();
  await page.getByRole("button", { name: "发消息", exact: true }).click();
  const log = page.getByRole("log");
  const gap = () =>
    log.evaluate((el) => el.scrollHeight - el.scrollTop - el.clientHeight);
  const frame = () =>
    page.evaluate(
      () =>
        new Promise((r) =>
          requestAnimationFrame(() => requestAnimationFrame(() => r())),
        ),
    );
  await log.getByText("历史消息 300", { exact: true }).waitFor();
  const handle = page.getByLabel("调整输入框高度");
  const height = (await edit.boundingBox()).height;
  await handle.press("ArrowUp");
  await frame();
  assert.ok((await edit.boundingBox()).height > height);
  assert.ok((await gap()) < 2);
  const offset = () =>
    log
      .locator('[data-id="151"]')
      .evaluate((el) => el.getBoundingClientRect().top);
  const previous = await log.evaluate((el) => {
    el.scrollTop = 22;
    return el.querySelector('[data-id="151"]').getBoundingClientRect().top;
  });
  await log.locator('[data-id="1"]').waitFor();
  await frame();
  assert.ok(
    Math.abs((await offset()) - previous) < 2,
    "位置变化 " + previous + " → " + (await offset()),
  );
  await page.waitForFunction(
    () =>
      document.querySelectorAll(".history-block .line").length > 0 &&
      document.querySelectorAll(".history-block .line").length < 200,
  );
  await edit.fill("翻页后不应回到底部");
  await frame();
  assert.ok(
    Math.abs((await offset()) - previous) < 2,
    "位置变化 " + previous + " → " + (await offset()),
  );
  await click("回到最新");
  await frame();
  assert.ok((await gap()) < 2);
});

test("草稿跨会话、重载、引用回复定位和 GBK 表情检查", async (t) => {
  const { page, click, entry, menu, open, shot, edit } = await screen(t);
  await edit.fill("可以，周五下午发。");
  await menu(4);
  await shot("menu");
  await entry("引用");
  await page.getByText("陈松", { exact: true }).first().click();
  await page.getByRole("button", { name: "发消息", exact: true }).click();
  assert.equal(await edit.innerText().then((s) => s.trimEnd()), "");
  await click("表情");
  await click("😀");
  await page.getByText(/含无法发送的字符/).waitFor();
  assert(
    await page.getByRole("button", { name: "发送", exact: true }).isDisabled(),
  );
  await page.reload({ waitUntil: "networkidle" });
  await open();
  assert.equal(
    await edit.innerText().then((s) => s.trimEnd()),
    "可以，周五下午发。",
  );
  await page.locator(".reply-draft").waitFor();
  await click("表情");
  await shot("emoji");
  await page.keyboard.press("Escape");
  await click("发送");
  await page.locator(".quoted").waitFor();
  await shot("reply");
  assert.equal(await edit.innerText().then((s) => s.trimEnd()), "");
  await page.locator(".quoted").click();
  await page.locator('.located[data-id="4"]').waitFor();
  await click("回到最新");
  await page.locator(".located").waitFor({ state: "detached" });
});

test("常用语分类、编辑、删除、光标插入和斜杠选中不发送", async (t) => {
  const { page, click, edit, shot } = await screen(t);
  await edit.fill("进展 ");
  await page.keyboard.press("End");
  await page.keyboard.press("Control+/");
  await click("新增");
  await page.getByLabel("分类", { exact: true }).fill("验收");
  await page.getByLabel("正文", { exact: true }).fill("明天跟进");
  await click("保存");
  await click("验收");
  await click("编辑常用语");
  await page.getByLabel("正文", { exact: true }).fill("明天跟进\n收到后确认");
  await click("保存");
  await page.getByRole("searchbox", { name: "搜索常用语" }).fill("验收");
  await shot("phrases");
  await page.locator(".phrase-insert").click();
  await page.waitForFunction(() =>
    document.querySelector(".rich-editor").textContent.includes("收到后确认"),
  );
  assert.match(await edit.textContent(), /^进展 明天跟进\n收到后确认/);
  await edit.fill("先看 https://");
  assert.equal(
    await page.getByRole("listbox", { name: "常用语建议" }).count(),
    0,
  );
  await edit.fill("草稿 ");
  await edit.press("End");
  await page.keyboard.insertText("/验收");
  await page.getByRole("listbox", { name: "常用语建议" }).waitFor();
  await edit.press("Enter");
  assert.equal(await edit.textContent(), "草稿 明天跟进\n收到后确认");
  assert.equal(
    await page.evaluate(() =>
      window.calls.some((c) =>
        ["send_message", "send_composition"].includes(c.cmd),
      ),
    ),
    false,
  );
  await click("常用语");
  await click("验收");
  await click("删除常用语");
  await click("确认删除");
  await page.locator(".phrase-insert").first().waitFor();
  assert.equal(
    await page.getByRole("button", { name: "验收", exact: true }).count(),
    0,
  );
});

test("拖到最低的输入框仍完整显示附件卡片", async (t) => {
  const { page, click } = await screen(t);
  await page.evaluate(() => window.presence("media"));
  await page.getByLabel("联系人列表").getByText("李川").click();
  await page.getByRole("button", { name: "发消息", exact: true }).click();
  const handle = page.getByLabel("调整输入框高度");
  for (let i = 0; i < 4; i++) await handle.press("ArrowDown");
  await click("选择文件");
  const card = page.locator(".compose-attachment");
  await card.waitFor();
  const [box, frame] = await Promise.all([
    card.boundingBox(),
    page.locator(".rich-editor").boundingBox(),
  ]);
  assert.ok(box.y >= frame.y && box.y + box.height <= frame.y + frame.height);
});
