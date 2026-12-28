import test from "node:test";
import assert from "node:assert/strict";
import { screen } from "../support/screen.mjs";

test("原生单聊图文按文档计一次未读，普通文件只允许取消传输", async (t) => {
  const { page, entry, menu } = await screen(t);
  await page.evaluate(() => {
    window.presence("media");
    window.directDocument(false);
  });
  const list = page.getByLabel("联系人列表");
  await list.getByText("李川").waitFor();
  assert.equal(await list.locator(".unread").innerText(), "1");
  await page.evaluate(() =>
    window.mockTransfer({
      id: 48,
      item: {
        uid: "pending-file",
        file: { name: "图例.zip", size: 99, image: false },
        outgoing: true,
        stage: "waiting",
        done: 0,
      },
    }),
  );
  await menu(48);
  assert.equal(await page.getByRole("menuitem", { name: "撤回" }).count(), 0);
  await entry("取消发送文件");
  await page.waitForFunction(() =>
    window.calls.some(
      (c) => c.cmd === "cancel_file" && c.args.uid === "pending-file",
    ),
  );
});

test("原生单聊图文同一气泡，双击复制文字，从图片撤回整条", async (t) => {
  const { page, click, menu, entry, shot } = await screen(t);
  await page.evaluate(() => window.presence("media"));
  await page.getByLabel("联系人列表").getByText("李川").click();
  await page.getByLabel("输入消息").waitFor();
  await page.evaluate(() => window.directDocument());
  const doc = page.locator(".direct-document");
  await doc.getByLabel("放大图片").waitFor();
  assert.deepEqual(
    await doc
      .locator(".line")
      .evaluateAll((els) => els.map((e) => e.dataset.id)),
    ["90", "91", "92"],
  );
  await doc.locator(".image-thumb img").waitFor();
  await shot("direct-document");
  await doc.getByText("边距已经调整了").dblclick();
  assert.equal(await page.evaluate(() => window.copied), "边距已经调整了");
  await menu(91);
  await entry("撤回");
  await page
    .getByText(/文字和图片一起撤回，对方已保存的副本无法收回/)
    .waitFor();
  await click("确认撤回");
  await page.locator(".recalled").waitFor();
  assert.equal(await doc.count(), 0);
  assert.equal(await page.locator(".recalled").count(), 1);
});

test("收到的连续消息：悬停时间和工具条在气泡旁边，不压住下一条", async (t) => {
  const { page } = await screen(t);
  await page.evaluate(() => window.receiveText("在吗"));
  const lines = page.locator(".messages .line[data-mine='false']");
  await lines.last().getByText("在吗").waitFor();
  const n = await lines.count();
  const first = lines.nth(n - 2);
  await first.hover();
  const tools = first.locator(":scope > small");
  await tools.locator(".line-tools").waitFor();
  const [own, bubble, bar, next] = await Promise.all([
    first.boundingBox(),
    first.locator(":scope > :not(small)").last().boundingBox(),
    tools.boundingBox(),
    lines.nth(n - 1).boundingBox(),
  ]);
  assert.ok(bar.y + bar.height <= own.y + own.height + 1, "stays in its row");
  assert.ok(bar.y + bar.height <= next.y, "clears the next message");
  assert.ok(bar.x >= bubble.x + bubble.width, "sits beside the bubble");
});

test("收到的多段图文：悬停工具条浮在本段上方，不压住下一段", async (t) => {
  const { page } = await screen(t);
  await page.evaluate(() => window.presence("media"));
  await page.getByLabel("联系人列表").getByText("李川").click();
  await page.getByLabel("输入消息").waitFor();
  await page.evaluate(() => window.directDocument(false));
  const first = page.locator('.direct-document .line[data-id="90"]');
  await first.hover();
  const tools = first.locator(":scope > small");
  await tools.locator(".line-tools").waitFor();
  const [own, bar, next] = await Promise.all([
    first.boundingBox(),
    tools.boundingBox(),
    page.locator('.direct-document .line[data-id="91"]').boundingBox(),
  ]);
  assert.ok(bar.y < own.y + own.height / 2, "toolbar sits over its own part");
  assert.ok(bar.y + bar.height <= next.y, "toolbar clears the next part");
});

test("原生文件端口就绪后可选择文件、粘贴图片和手动接收", async (t) => {
  const { page, click, shot, edit } = await screen(t);
  await page.evaluate(() => window.presence("media"));
  await page.getByLabel("联系人列表").getByText("李川").click();
  await page
    .locator('[title="192.0.2.13:9012 · UTF-8"]', {
      hasText: "内网通 · 192.0.2.13",
    })
    .waitFor();
  await click("选择文件");
  await click("发送");
  await click("确认发送");
  await page.getByRole("dialog").waitFor({ state: "hidden" });
  await edit.evaluate(async (el) => {
    const c = document.createElement("canvas");
    c.width = 128;
    c.height = 60;
    const ctx = c.getContext("2d");
    ctx.fillStyle = "#078976";
    ctx.fillRect(0, 0, 128, 60);
    ctx.fillStyle = "white";
    ctx.font = "18px sans-serif";
    ctx.fillText("uTalk", 40, 38);
    const data = new DataTransfer();
    data.items.add(
      new File([await new Promise((r) => c.toBlob(r))], "样图.png", {
        type: "image/png",
      }),
    );
    el.dispatchEvent(
      new ClipboardEvent("paste", {
        clipboardData: data,
        bubbles: true,
        cancelable: true,
      }),
    );
  });
  await page.getByAltText("待发送图片").waitFor();
  await click("发送");
  assert.equal(await page.getByText(/作为 PNG 文件发送/).count(), 0);
  await click("确认发送");
  await page.getByRole("dialog").waitFor({ state: "hidden" });
  const calls = await page.evaluate(() =>
    window.calls
      .filter((c) => c.cmd === "send_composition")
      .map((c) => c.args.draft),
  );
  assert.deepEqual(
    calls.map((c) => c.parts[0].kind),
    ["file", "image"],
  );
  assert.deepEqual(
    calls[0].parts.map((p) => p.token),
    ["picked"],
  );
  assert(calls[1].parts[0].data.startsWith("iVBOR"));
  for (const args of calls) {
    assert.equal(args.peer.discovery_only, true);
    assert.equal(args.peer.nwt_uid, "a".repeat(32));
    assert.equal(args.peer.native_file_port, 49201);
  }
  await page.evaluate(() =>
    window.receiveNative("[图片] 图片-17.png", {
      uid: "received",
      file: { name: "图片-17.png", size: 0, image: true },
      stage: "waiting",
      done: 0,
      outgoing: false,
      path: null,
    }),
  );
  await page.getByText(/接收后显示大小/).waitFor();
  assert.equal(
    await page.evaluate(() =>
      window.calls.some((c) => c.cmd === "accept_file"),
    ),
    false,
  );
  await page.evaluate(() =>
    window.receiveNative("[图片] 已缓存.png", {
      uid: "cached",
      file: { name: "已缓存.png", size: 68, image: true },
      stage: "waiting",
      done: 0,
      outgoing: true,
      path: null,
      image_acknowledged: true,
    }),
  );
  await page.getByText("图片消息已送达").waitFor();
  await page.getByText(/可能已有缓存/).waitFor();
  await page.evaluate(() =>
    window.receiveNative("[图片] 无回执.png", {
      uid: "unconfirmed-image",
      classic_document: "b".repeat(32),
      file: { name: "无回执.png", size: 68, image: true },
      stage: "waiting",
      done: 0,
      outgoing: true,
      path: null,
    }),
  );
  const unconfirmed = page
    .locator(".file-card")
    .filter({ hasText: "无回执.png" });
  await unconfirmed.getByText("图片已发出，未确认下载").waitFor();
  assert.equal(await unconfirmed.getByText("图片消息已送达").count(), 0);
  await shot("native-files");
  const policy = page.getByLabel("同名处理");
  await policy.selectOption("replace");
  await page.getByRole("button", { name: "选择文件…", exact: true }).waitFor();
  await policy.selectOption("rename");
  await click("接收");
  await page.waitForFunction(() =>
    window.calls.some(
      (c) => c.cmd === "accept_file" && c.args.uid === "received",
    ),
  );
  await page.evaluate(() => window.presence("chat"));
  await page.getByText(/内网通 · 仅文字 ·/).waitFor();
  await click("选择文件");
  await click("发送");
  await page
    .getByRole("dialog")
    .getByText(/待发 24 小时/)
    .waitFor();
  await click("确认发送");
  await page.locator(".queued-line").getByText("等待文件通道").waitFor();
  assert.equal(
    await page.evaluate(
      () => window.calls.filter((c) => c.cmd === "enqueue_composition").length,
    ),
    1,
  );
});

test("原生聊天无需互通即可发送中文、换行和表情，通道未就绪时排队", async (t) => {
  const { page, shot, edit } = await screen(t);
  const list = page.getByLabel("联系人列表");
  await page.evaluate(() => window.presence("chat"));
  await list.getByText("李川").click();
  await page
    .locator('[title="192.0.2.13:9012 · UTF-8"]', {
      hasText: "内网通 · 仅文字 · 192.0.2.13",
    })
    .waitFor();
  await page.getByRole("button", { name: "选择文件", exact: true }).waitFor();
  await page.getByRole("button", { name: "截图", exact: true }).waitFor();
  await page.evaluate(() =>
    window.receiveNative("开发环境已经更新，下午一起看下？"),
  );
  await page
    .getByText("开发环境已经更新，下午一起看下？", { exact: true })
    .first()
    .waitFor();
  await edit.fill("中".repeat(4097));
  await page.getByText(/内网通文字最多 4096/).waitFor();
  assert(
    await page.getByRole("button", { name: "发送", exact: true }).isDisabled(),
  );
  const body = "可以，下午两点见。\n会议室 A & B 👋";
  await edit.fill(body);
  await edit.press("Enter");
  await page
    .getByText(/已送达/)
    .first()
    .waitFor();
  const sent = await page.evaluate(
    () => window.calls.find((c) => c.cmd === "send_message").args,
  );
  assert.equal(sent.text, body);
  assert.equal(sent.peer.nwt_uid, "a".repeat(32));
  assert.equal(sent.peer.native_chat, true);
  assert.equal(sent.peer.nwt_thread, true);
  assert.equal(sent.peer.discovery_only, true);
  await shot("native-chat");
  await page.setViewportSize({ width: 820, height: 580 });
  await shot("native-chat-small");
  await page.evaluate(() => window.presence("native"));
  await page
    .locator(".peer-security")
    .getByText(/在线 · 仅名片/)
    .waitFor();
  await edit.fill("连接中 🐦");
  await edit.press("Enter");
  await page.locator(".queued-line").getByText("等待文字通道").waitFor();
  assert.deepEqual(
    await page.evaluate(() =>
      window.calls
        .filter((c) => ["send_message", "enqueue_text"].includes(c.cmd))
        .map((c) => c.cmd),
    ),
    ["send_message", "enqueue_text"],
  );
});

test("内网通推广默认折叠，原文可展开，复制、引用和最近会话只显示正文", async (t) => {
  const { page, click, menu, entry, shot } = await screen(t);
  const raw =
    "1--我在用内网通，比飞鸽改进了很多，你看看。http://www.51nwt.com/feige.htm";
  await page.getByText("陈松", { exact: true }).first().click();
  await page.locator('.line[data-id="6"]').waitFor();
  await page.evaluate((raw) => window.receiveNwt(raw), raw);
  const row = page.locator('.line[data-id="77"]');
  const bubble = row.locator(".bubble");
  await row.getByRole("button", { name: "查看原文" }).waitFor();
  assert.equal(await bubble.textContent(), "1");
  assert.equal(await page.getByText(/51nwt/).count(), 0);
  await shot("folded");
  await click("查看原文");
  assert.equal(await bubble.textContent(), raw);
  await shot("original");
  await click("收起原文");
  assert.equal(await bubble.textContent(), "1");
  await menu(77);
  await entry("复制");
  assert.equal(await page.evaluate(() => window.copied), "1");
  await click("会话");
  const recent = page.getByLabel("最近会话");
  await recent.getByText("陈松").waitFor();
  assert.equal(
    await recent.locator(".person small").filter({ hasText: /^1$/ }).count(),
    1,
  );
  assert.equal(await recent.getByText(/51nwt/).count(), 0);
  await menu(77);
  await entry("引用");
  assert.match(await page.locator(".reply-draft").innerText(), /1/);
  assert.doesNotMatch(await page.locator(".reply-draft").innerText(), /51nwt/);
  await page.setViewportSize({ width: 390, height: 680 });
  await click("查看原文");
  assert(await row.evaluate((e) => e.scrollWidth <= e.clientWidth + 1));
  await shot("original-small");
});

test("内网通单聊：对方输入时标题显示正在输入，本机输入时通知对方", async (t) => {
  const { page, edit } = await screen(t);
  await page.evaluate(() => window.presence("chat"));
  await page.getByLabel("联系人列表").getByText("李川").click();
  await edit.waitFor();
  const header = page.locator(".conversation > header");
  const subtitle = header.locator(".peer-security p");
  await subtitle.getByText("内网通").waitFor();
  assert.equal(
    await page.evaluate(
      () => window.calls.filter((c) => c.cmd === "native_typing").length,
    ),
    0,
  );
  await edit.pressSequentially("在");
  await page.waitForFunction(() =>
    window.calls.some(
      (c) =>
        c.cmd === "native_typing" && c.args.peer.addr === "192.0.2.13:2425",
    ),
  );
  await edit.pressSequentially("吗");
  assert.equal(
    await page.evaluate(
      () => window.calls.filter((c) => c.cmd === "native_typing").length,
    ),
    1,
    "throttled",
  );
  await page.evaluate(() => window.peerTyping());
  await subtitle.getByText("正在输入…").waitFor();
  await page.evaluate(() => window.peerTyping("a"));
  await subtitle
    .getByText("正在输入…")
    .waitFor({ state: "hidden", timeout: 7000 });
  await subtitle.getByText("内网通").waitFor();
});
