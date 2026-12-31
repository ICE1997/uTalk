import test from "node:test";
import assert from "node:assert/strict";
import { screen } from "../support/screen.mjs";
import { pasteImages } from "../support/actions.mjs";

test("连续图文仅第一条文字带引用，签名分段与原生拆分规则独立", async (t) => {
  const { page } = await screen(t);
  const results = await page.evaluate(async () => {
    const { lengthError } = await import("/src/lib/delivery.ts");
    const native = { native_chat: true, native_file_port: 49201 };
    const room = { seat: { native: {} } };
    const signed = { fingerprint: "a".repeat(64) };
    const reply = { excerpt: "源".repeat(120), name: "李川" };
    const text = (size) => ({ kind: "text", text: "🍎".repeat(size) });
    const images = Array.from({ length: 17 }, () => ({ kind: "image" }));
    const fits = (contact, parts, queued = true) =>
      !lengthError(contact, parts, reply, queued);
    return {
      joined: fits(native, [text(2000), images[0], text(1973)]),
      overflow: fits(native, [text(2000), images[0], text(1974)]),
      split: fits(native, [text(3973), ...images, text(4096)]),
      firstText: fits(native, [...images, text(3974)]),
      signed: fits(signed, [text(4096), images[0], text(4096)]),
      room: fits(room, [text(3970), images[0]], false),
      roomOverflow: fits(room, [text(3971), images[0]], false),
    };
  });
  assert.deepEqual(results, {
    joined: true,
    overflow: false,
    split: true,
    firstText: false,
    signed: true,
    room: true,
    roomOverflow: false,
  });
});

test("内网通切换作为图片时重算连续图文字数，分开发送的正文各有上限", async (t) => {
  const { page, click, edit } = await screen(t);
  await page.evaluate(() => {
    window.presence("media");
    window.pickImage = true;
  });
  await page.getByLabel("联系人列表").getByText("李川").click();
  await edit.fill("前".repeat(3000));
  await edit.press("End");
  await click("选择文件");
  await edit.getByAltText("待发送图片").waitFor();
  await edit.press(
    // Native caret movement follows the host browser, not the emulated OS.
    process.platform === "darwin" ? "Meta+ArrowDown" : "Control+End",
  );
  await page.keyboard.insertText("后".repeat(2000));
  const sent = () =>
    page.evaluate(
      () => window.calls.filter((c) => c.cmd === "send_composition").length,
    );
  const send = page.getByRole("button", { name: "发送", exact: true });
  await click("改为图片发送 设计稿.png");
  await page.getByText(/内网通文字最多 4096/).waitFor();
  assert.ok(await send.isDisabled());
  assert.equal(await sent(), 0);
  await click("改为文件发送 设计稿.png");
  await click("发送");
  await page.waitForFunction(() =>
    window.calls.some((c) => c.cmd === "send_composition"),
  );
  assert.equal(await sent(), 1);
});

test("内网通离线图文校验总字数，17 张图片占用两项且容量不足时整批不入队", async (t) => {
  const { page, click, edit } = await screen(t);
  await page.evaluate(() => {
    window.presence("native");
    window.outbox = Array.from({ length: 31 }, (_, index) => ({
      key: "192.0.2.13:2425",
      id: index + 1,
      body: "排队" + index,
      state: "waiting",
    }));
  });
  await page.getByLabel("联系人列表").getByText("李川").click();
  await page.locator(".queued-line").nth(30).waitFor();
  await edit.fill("字".repeat(4097));
  await edit.press("End");
  await pasteImages(edit, 17);
  await edit.getByAltText("待发送图片").nth(16).waitFor();
  await page.getByText(/离线文字最多 4096/).waitFor();
  assert.equal(
    await page.getByRole("button", { name: "发送", exact: true }).isDisabled(),
    true,
  );
  await edit.fill("字".repeat(4096));
  await edit.press("End");
  await pasteImages(edit, 17);
  await edit.getByAltText("待发送图片").nth(16).waitFor();
  await click("发送");
  await page.getByText(/最多保留 32 项/).waitFor();
  assert.equal(
    await page.evaluate(() =>
      window.calls.some((c) => c.cmd === "enqueue_composition"),
    ),
    false,
  );
  await page.evaluate(() => {
    window.outbox = [];
    window.queueChanged("192.0.2.13:2425");
  });
  await page.locator(".queued-line").first().waitFor({ state: "detached" });
  assert.equal(await page.locator(".queued-line").count(), 0);
  await click("发送");
  await page.locator(".queued-line").nth(1).waitFor();
  assert.deepEqual(
    await page.evaluate(() => window.outbox.map((item) => item.images)),
    [16, 1],
  );
});

test("在线选图后掉线仍保留文件令牌、名称和图片选择", async (t) => {
  const { page, click, edit } = await screen(t);
  await page.evaluate(() => (window.pickImage = true));
  await click("选择文件");
  await edit.getByAltText("待发送图片").waitFor();
  await click("改为图片发送 设计稿.png");
  await page.evaluate(() => window.peerOffline());
  await page.locator(".peer-security").getByText(/^离线/).waitFor();
  const mode = page.getByRole("button", { name: "改为文件发送 设计稿.png" });
  assert.equal(await mode.getAttribute("aria-pressed"), "true");
  await click("发送");
  await page.waitForFunction(() =>
    window.calls.some((c) => c.cmd === "enqueue_composition"),
  );
  const calls = await page.evaluate(() =>
    window.calls.filter((c) =>
      ["send_composition", "enqueue_composition"].includes(c.cmd),
    ),
  );
  assert.deepEqual(
    calls.map((c) => c.cmd),
    ["enqueue_composition"],
  );
  assert.deepEqual(calls[0].args.draft.parts, [
    { kind: "file", token: "photo-token", picture: true },
  ]);
});

test("内网通离线可截图粘贴、插入自定义表情、选图和拖入文件夹，图文按顺序入队", async (t) => {
  const { page, click, menu, entry, edit } = await screen(t);
  await page.evaluate(() => window.imagePost());
  await menu(36);
  await entry("收藏为表情");
  await page.getByText("已添加到自定义表情").waitFor();
  await page.evaluate(() => window.presence("media"));
  await page.getByLabel("联系人列表").getByText("李川").click();
  await page.evaluate(() => window.peerOffline("192.0.2.13:2425"));
  await page.locator(".peer-security").getByText(/^离线/).waitFor();
  await edit.fill("请看这张图");
  await edit.press("End");
  await click("截图");
  await page.locator(".clip-hint").waitFor();
  await pasteImages(edit, 1);
  const images = edit.getByAltText("待发送图片");
  await images.first().waitFor();
  await click("表情");
  await click("发送自定义表情 1");
  await images.nth(1).waitFor();
  await page.evaluate(() => (window.pickImage = true));
  await click("选择文件");
  await images.nth(2).waitFor();
  await page.locator(".messages").evaluate((el) => {
    const { x, y } = el.getBoundingClientRect();
    window.dropTest([(x + 40) * devicePixelRatio, (y + 36) * devicePixelRatio]);
  });
  await edit.getByText("设计资料").waitFor();
  await click("改为图片发送 设计稿.png");
  await click("发送");
  await page.waitForFunction(() =>
    window.calls.some((c) => c.cmd === "enqueue_composition"),
  );
  const { calls, outbox } = await page.evaluate(() => ({
    calls: window.calls,
    outbox: window.outbox,
  }));
  const sent = calls.filter((c) =>
    ["send_composition", "enqueue_composition", "enqueue_text"].includes(c.cmd),
  );
  assert.deepEqual(
    sent.map((c) => c.cmd),
    ["enqueue_composition"],
  );
  const { parts } = sent[0].args.draft;
  assert.deepEqual(
    parts.map((p) => p.kind),
    ["text", "image", "image", "file", "file"],
  );
  assert.ok(parts[1].data && parts[2].data);
  assert.deepEqual(parts[3], {
    kind: "file",
    token: "photo-token",
    picture: true,
  });
  assert.deepEqual(parts[4], {
    kind: "file",
    token: "folder-token",
    picture: false,
  });
  assert.equal(outbox.length, 2);
  assert.equal(outbox[0].images, 3);
  assert.equal(outbox[0].body, "请看这张图[图片][图片][图片]");
  const log = page.getByRole("log");
  await log.getByText(outbox[0].body, { exact: true }).waitFor();
  assert.equal(
    await log.evaluate((el) =>
      [...el.childNodes].some(
        (node) =>
          node.nodeType === Node.TEXT_NODE && node.textContent.trim() === "0",
      ),
    ),
    false,
  );
  assert.equal(outbox[1].file.items, 18);
  assert.equal(await edit.textContent(), "");
});

test("会话增强：连续按方向键看图，双向旋转，切换时复位，窄窗口可操作", async (t) => {
  const { page, click, shot } = await screen(t);
  await page.evaluate(() => {
    window.imagePost();
    const pic = (uid, name) => ({
      uid,
      file: { name, size: 80, image: true },
      stage: "completed",
      outgoing: false,
      done: 80,
    });
    const first = pic("image", "样图.png");
    const second = pic("image37", "第二张.png");
    const third = pic("image38", "第三张.png");
    window.neighbors = {
      image: [null, second],
      image37: [first, third],
      image38: [second, null],
    };
  });
  await click("放大图片");
  const frame = page.locator(".picture-body");
  const next = frame.locator('button[aria-label="下一张"]:enabled');
  const heading = frame.locator(".picture-heading");
  await next.waitFor();
  await page.keyboard.press("ArrowRight");
  await heading.getByText("第二张.png").waitFor();
  await next.waitFor();
  await page.keyboard.press("ArrowRight");
  await heading.getByText("第三张.png").waitFor();
  await frame.locator('button[aria-label="旋转"]:enabled').waitFor();
  await page.keyboard.press("r");
  await heading.getByText(/90°/).waitFor();
  await page.keyboard.press("Shift+r");
  assert.doesNotMatch(await heading.innerText(), /°/);
  await page.setViewportSize({ width: 390, height: 680 });
  // Narrow: one row, without 1:1 and counter-clockwise (keys still work).
  const tools = frame.locator(".picture-tools");
  const rows = await tools.evaluate(
    (el) =>
      new Set(
        [...el.children]
          .filter((c) => getComputedStyle(c).display !== "none")
          .map((c) => {
            const r = c.getBoundingClientRect();
            return Math.round((r.top + r.bottom) / 2);
          }),
      ).size,
  );
  assert.equal(rows, 1);
  await click("旋转");
  await click("旋转");
  await click("旋转");
  await heading.getByText(/270°/).waitFor();
  await shot("chat-images");
  assert.ok(await frame.evaluate((el) => el.scrollWidth <= el.clientWidth + 1));
  await page.keyboard.press("ArrowLeft");
  await heading.getByText("第二张.png").waitFor();
  assert.doesNotMatch(await heading.innerText(), /°/);
  await click("上一张");
  await heading.getByText("样图.png").waitFor();
  assert.ok(await page.getByRole("button", { name: "上一张" }).isDisabled());
});

test("收藏图片表情、预览后取消、删除表情", async (t) => {
  const { page, click, menu, entry } = await screen(t);
  await page.evaluate(() => window.imagePost());
  await menu(36);
  await entry("收藏为表情");
  await page.getByText("已添加到自定义表情").waitFor();
  await click("表情");
  await click("发送自定义表情 1");
  await page.getByAltText("待发送图片").waitFor();
  await click("移除 自定义表情.png");
  await click("表情");
  await click("移除自定义表情 1");
  assert.equal(await page.getByText("自定义表情", { exact: true }).count(), 0);
  assert.equal(
    await page.evaluate(() =>
      window.calls.some((c) => c.cmd === "send_composition"),
    ),
    false,
  );
});

test("原生图片预览支持滚轮、拖拽和双击复位", async (t) => {
  const { page, click, shot } = await screen(t);
  await page.evaluate(() => window.presence("media"));
  await page.getByLabel("联系人列表").getByText("李川").click();
  await page.evaluate(() =>
    window.receiveNative("[图片]", {
      uid: "zoom-test",
      file: { name: "排期.png", size: 25000, image: true },
      stage: "completed",
      outgoing: false,
      path: "D:/Files/排期.png",
      done: 25000,
    }),
  );
  await click("放大图片");
  const view = page.locator(".picture-view");
  await view.locator("img").waitFor();
  await view.hover();
  await page.mouse.wheel(0, -200);
  await page.waitForFunction(() => {
    const view = document.querySelector(".picture-view");
    return view.scrollWidth > view.clientWidth;
  });
  const box = await view.boundingBox();
  await page.mouse.down();
  await page.mouse.move(box.x + 100, box.y + 100, { steps: 8 });
  await page.mouse.up();
  assert.ok(await view.evaluate((v) => v.scrollLeft > 0));
  await shot("zoom");
  await view.dblclick();
  await page.waitForFunction(() => {
    const view = document.querySelector(".picture-view");
    return view.scrollWidth === view.clientWidth;
  });
  await click("原始大小");
  const percent = page.locator(".picture-tools span");
  await page.getByText("100%", { exact: true }).waitFor();
  assert.equal(
    await view.locator("img").evaluate((el) => el.clientWidth),
    1440,
  );
  await click("旋转");
  assert.equal(await percent.textContent(), "100%");
  await page.keyboard.press("0");
  await page.waitForFunction(
    () => document.querySelector(".picture-tools span").textContent !== "100%",
  );
  await page.keyboard.press("1");
  await page.getByText("100%", { exact: true }).waitFor();
  await page.keyboard.press("-");
  await page.getByText("80%", { exact: true }).waitFor();
});

test("粘贴在访达或资源管理器中复制的文件，按拖入处理，不当作图片", async (t) => {
  const { page, edit } = await screen(t);
  await page.evaluate(() => window.presence("media"));
  await page.getByLabel("联系人列表").getByText("李川").click();
  await edit.click();
  await page.evaluate(() => {
    window.clipboardFiles = true;
    // A copied file: the web paste carries its contents but no path.
    const data = new DataTransfer();
    data.items.add(new File(["x"], "排期.xlsx"));
    document
      .querySelector(".ProseMirror")
      .dispatchEvent(
        new ClipboardEvent("paste", { clipboardData: data, bubbles: true }),
      );
  });
  await page.locator(".compose-attachment").getByText("排期.xlsx").waitFor();
  const picks = await page.evaluate(() =>
    window.calls.filter((c) => c.cmd === "choose_files").map((c) => c.args),
  );
  assert.deepEqual(picks, [{ dropToken: "paste-token", folder: false }]);
});
