import test from "node:test";
import assert from "node:assert/strict";
import { screen } from "../support/screen.mjs";

const rows = (page) => page.locator(".queued-line");
const line = (page, id) =>
  rows(page).and(page.locator('[data-queued-id="' + id + '"]'));
const actions = (page) =>
  page.evaluate(() =>
    window.calls.filter(({ cmd }) =>
      [
        "submit_queued",
        "enqueue_text",
        "send_composition",
        "send_message",
        "cancel_queued",
      ].includes(cmd),
    ),
  );

test("交错待发按原顺序显示，气泡编辑只改变正文，保留引用和有效期", async (t) => {
  const { page, edit, click, entry, shot } = await screen(t);
  const expires = Math.floor(Date.now() / 1000) + 86400;
  await page.evaluate((expires) => {
    window.peerOffline();
    window.outbox = [
      { id: 3, body: "排期.xlsx", file: { size: 4096, attempts: 0 } },
      { id: 1, body: "第一版", reply: 4 },
      { id: 4, body: "", images: 1 },
      { id: 2, body: "看图[图片]再回复", images: 1, reply: 90 },
    ].map((row) => ({ ...row, key: "a", state: "waiting", expires }));
    window.queueChanged();
    window.pauseQueue = true;
  }, expires);
  await line(page, 1).getByText("周五可以发第一版吗？").waitFor();
  await line(page, 2).getByText("引用消息").waitFor();
  await line(page, 4).getByText("[图片]", { exact: true }).waitFor();
  assert.equal(await rows(page).getByLabel("编辑待发消息").count(), 1);
  await edit.fill("另一个草稿");
  await click("编辑待发消息");
  const field = page.getByLabel("编辑待发文字");
  await field.fill("周五上午发给你");
  await shot("queued-edit");
  await click("保存修改");
  await page.waitForFunction(() => !!window.releaseQueue);
  assert(await page.getByRole("button", { name: "保存修改" }).isDisabled());
  await page.evaluate(() => window.releaseQueue());
  await line(page, 1).getByText("周五上午发给你").waitFor();
  await line(page, 1).getByText("周五可以发第一版吗？").waitFor();
  assert.equal(await edit.innerText(), "另一个草稿");
  assert.deepEqual(
    await rows(page).evaluateAll((nodes) =>
      nodes.map((n) => Number(n.dataset.queuedId)),
    ),
    [1, 2, 3, 4],
  );
  const saved = (await actions(page))[0];
  assert.equal(saved.cmd, "enqueue_text");
  assert.deepEqual(saved.args.schedule, { id: 1, manual: false, ttl: null });
  const edited = await page.evaluate(() =>
    window.outbox.find((i) => i.id === 1),
  );
  assert.equal(edited.reply, 4);
  assert.equal(edited.expires, expires);

  await click("会话设置");
  await entry("待发送消息");
  const list = page.getByLabel("待发送列表");
  await list.getByText("周五上午发给你").waitFor();
  assert.equal(await list.getByLabel("编辑待发送").count(), 1);
  assert.deepEqual(
    await list
      .locator("li")
      .evaluateAll((nodes) => nodes.map((n) => Number(n.dataset.queuedId))),
    [1, 2, 3, 4],
  );
  await page.keyboard.press("Escape");
  await line(page, 2).getByLabel("取消待发消息").click();
  await line(page, 2).waitFor({ state: "detached" });
  assert.deepEqual(
    (await actions(page)).map((c) => [c.cmd, c.args.id]),
    [
      ["enqueue_text", undefined],
      ["cancel_queued", 2],
    ],
  );
  await page.setViewportSize({ width: 390, height: 660 });
  await click("编辑待发消息");
  await field.waitFor();
  await shot("queued-narrow");
  assert(
    await line(page, 1).evaluate(
      (el) =>
        el.getBoundingClientRect().bottom <=
        el.closest(".messages").getBoundingClientRect().bottom + 1,
    ),
  );
  assert(
    await page
      .locator(".messages")
      .evaluate((e) => e.scrollWidth <= e.clientWidth + 1),
  );
  await field.press("Escape");
  await field.waitFor({ state: "detached" });
});

test("气泡重试仅提交原任务一次，未知、过期、来源失效及 MCP 任务不可重发", async (t) => {
  const { page, click, entry, shot } = await screen(t);
  await page.evaluate(() => {
    window.outbox = [
      { id: 1, state: "changed", reply: 4, body: "原引用已撤回" },
      { id: 2, state: "unknown", body: "收件方未确认" },
      { id: 3, state: "manual", body: "过期项", expires: 1 },
      { id: 4, state: "failed", body: "来自工具", mcp: true },
      { id: 5, state: "sending", body: "正在提交" },
      { id: 6, state: "failed", body: "图文[图片]", images: 1 },
    ].map((row) => ({ ...row, key: "a" }));
    window.queueChanged();
  });
  await line(page, 1)
    .getByText(/引用已失效/)
    .waitFor();
  assert.equal(
    await line(page, 1).getByText("周五可以发第一版吗？").count(),
    0,
  );
  await line(page, 2)
    .getByText(/结果未知/)
    .waitFor();
  await line(page, 3).getByText("已过期").waitFor();
  await line(page, 5).getByText("发送中").waitFor();
  await line(page, 6).getByText("发送失败").waitFor();
  assert.equal(await rows(page).getByLabel("重试待发消息").count(), 1);
  assert.equal(await rows(page).getByLabel("编辑待发消息").count(), 0);
  await shot("queued-retry");
  await line(page, 6)
    .getByLabel("重试待发消息")
    .evaluate((button) => {
      button.click();
      button.click();
    });
  await line(page, 6).waitFor({ state: "detached" });
  const commands = await actions(page);
  assert.equal(commands.length, 1);
  assert.equal(commands[0].cmd, "submit_queued");
  assert.equal(commands[0].args.id, 6);
  assert.equal(commands[0].args.key, "a");
  assert.equal(commands[0].args.peer.host, "pc-a");

  await click("会话设置");
  await entry("待发送消息");
  const list = page.getByLabel("待发送列表");
  await list.getByText("已过期").waitFor();
  assert.equal(
    await list.getByRole("button", { name: /编辑待发送|立即发送/ }).count(),
    0,
  );
  await page.keyboard.press("Escape");
  await page.evaluate(() => {
    window.outbox = [{ id: 8, key: "a", state: "failed", body: "重试前变化" }];
    window.queueChanged();
  });
  await line(page, 8).getByLabel("重试待发消息").waitFor();
  await page.evaluate(() => window.replaceDevice());
  await line(page, 8).getByText("设备身份异常").waitFor();
  assert.equal(await line(page, 8).getByLabel("重试待发消息").count(), 0);
  assert.equal((await actions(page)).length, 1);
});

test("原生图文等通道就绪后可重试，超过时限自动收起重试操作", async (t) => {
  const { page } = await screen(t);
  await page.evaluate(() => {
    window.presence("native");
    const key = "192.0.2.13:2425";
    window.outbox = [
      { key, id: 9, body: "会议室[图片]", images: 1, state: "waiting" },
      { key, id: 10, body: "旧图[图片]", images: 1, state: "failed" },
    ];
  });
  await page.getByLabel("联系人列表").getByText("李川").click();
  await page.getByRole("button", { name: "发消息", exact: true }).click();
  await line(page, 9).getByText("等待文字通道").waitFor();
  await page.evaluate(() => window.presence("chat"));
  await line(page, 9).getByText("等待文件通道").waitFor();
  assert.equal(await rows(page).getByLabel("重试待发消息").count(), 0);
  await page.evaluate(() => window.presence("media"));
  await line(page, 9).getByText("等待发送").waitFor();
  await line(page, 10).getByLabel("重试待发消息").waitFor();
  await page.evaluate(() => {
    window.outbox[1].expires = (Date.now() + 350) / 1000;
    window.queueChanged(window.outbox[1].key);
  });
  await line(page, 10).getByText("已过期").waitFor();
  assert.equal(await rows(page).getByLabel("重试待发消息").count(), 0);
  assert.deepEqual(await actions(page), []);
});
