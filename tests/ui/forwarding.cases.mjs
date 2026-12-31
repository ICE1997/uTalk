import test from "node:test";
import assert from "node:assert/strict";
import { screen } from "../support/screen.mjs";

test("合并转发到联系人和原生群，按原顺序预览，仅重试失败的附件", async (t) => {
  const { page, menu, entry, click, shot } = await screen(t);
  await page.evaluate(() => {
    window.groupTransfer();
    window.failForward = true;
  });
  await menu(4);
  await entry("多选");
  await page.locator('.line[data-id="3"]').click();
  await page.locator('.line[data-id="2"]').click();
  await page.keyboard.press("Control+Shift+f");
  await click("合并转发");
  const rows = page.locator(".recipient-list");
  await rows.getByText("陈松").click();
  await rows.getByText("绘图小组").click();
  await shot("merged");
  await click("确认转发");
  await page.getByText("已提交 3 项，失败 1 项").waitFor();
  await click("仅重试失败项（1）");
  await page.getByText("已提交 4 项，失败 0 项").waitFor();
  const calls = await page.evaluate(() =>
    window.calls.filter((c) =>
      ["post_room", "send_message", "forward_file"].includes(c.cmd),
    ),
  );
  const direct = calls.filter((c) => !c.args.room);
  const group = calls.filter((c) => c.args.room);
  assert.deepEqual(
    direct.map((c) => c.cmd),
    ["send_message", "forward_file"],
  );
  assert.deepEqual(
    group.map((c) => c.cmd),
    ["post_room", "forward_file", "forward_file"],
  );
  assert.deepEqual(group[1].args, group[2].args);
  assert.match(group[1].args.room.id, /^nwt:/);
  const text = direct[0].args.text;
  assert.equal(text, group[0].args.text);
  assert.match(
    text,
    /^【聊天记录 · 1\/1】\nDESKTOP-UT01　\d{4}-.*\n│ 可以，我把排期发给你。\n林清　.*\n│ \[文件\] 排期.xlsx\n林清　.*\n│ 周五可以发第一版吗？$/u,
  );
  assert.ok(!text.includes("D:/"));
  await click("完成");
  // The conversation list shows the forward as one item, not its first line.
  await click("会话");
  const preview = page.locator(".person", { hasText: "绘图小组" });
  await preview.getByText("我：[聊天记录]").waitFor();
  assert.equal(await preview.getByText(/聊天记录 · /).count(), 0);
});

test("合并转发给已离线的内网通联系人，同一收件人的记录和附件一起入队", async (t) => {
  const { page, click, menu, entry } = await screen(t);
  await page.evaluate(() => {
    window.presence("ready");
    window.presence("gone");
  });
  await menu(4);
  await entry("多选");
  await page.locator('.line[data-id="3"]').click();
  await page.keyboard.press("Control+Shift+f");
  await click("合并转发");
  const rows = page.locator(".recipient-list");
  await rows
    .locator("button")
    .filter({ hasText: "李川" })
    .filter({ hasText: "待发" })
    .click();
  await rows.getByText("陈松").click();
  await click("确认转发");
  await page.getByRole("dialog").waitFor({ state: "detached" });
  const { direct, legacy, queue } = await page.evaluate(() => ({
    direct: window.calls.filter((c) => c.cmd === "forward_direct"),
    legacy: window.calls.filter((c) =>
      ["send_message", "forward_file"].includes(c.cmd),
    ),
    queue: window.outbox,
  }));
  assert.equal(direct.length, 1);
  const { plan } = direct[0].args;
  assert.equal(plan.target.wait, true);
  assert.equal(plan.source, "a");
  assert.deepEqual(
    plan.items.map((x) => x.ids),
    [[3, 4], [3]],
  );
  assert.match(plan.items[0].text, /周五可以发第一版吗/);
  assert.ok(!JSON.stringify(plan).includes("D:/"));
  assert.deepEqual(
    legacy.map((x) => x.cmd),
    ["send_message", "forward_file"],
  );
  assert.equal(queue.length, 2);
  assert.ok(
    queue.every((x) => x.key === plan.target.key && x.state === "waiting"),
  );
});

test("逐条转发可选择群聊，合并卡片可展开且转发不触发提及", async (t) => {
  const { page, menu, entry, click, shot } = await screen(t);
  await page.evaluate(() => window.invite());
  await click("群聊");
  await page.getByText("绘图小组").click();
  await click("查看邀请");
  await click("接受邀请");
  await page.getByLabel("输入消息").waitFor();
  await click("会话");
  await page.getByText("林清", { exact: true }).first().click();
  await menu(2);
  await entry("转发");
  await page.locator(".recipient-list").getByText("绘图小组").click();
  await click("确认转发");
  await page.getByRole("dialog").waitFor({ state: "detached" });
  await menu(4);
  await entry("多选");
  await page.locator('.line[data-id="1"]').click();
  await click("转发");
  await click("合并转发");
  await page.locator(".recipient-list").getByText("绘图小组").click();
  await click("确认转发");
  await page.getByRole("dialog").waitFor({ state: "detached" });
  const posts = await page.evaluate(() =>
    window.calls.filter((c) => c.cmd === "post_room").map((c) => c.args),
  );
  assert.equal(posts[0].text, "可以，我把排期发给你。");
  assert.deepEqual(posts[1].mentions, []);
  assert.match(posts[1].text, /^【uTalk 聊天记录 · 1\/1】/u);
  await page.evaluate((body) => window.receiveText(body), posts[1].text);
  await page.locator(".transcript-card").click();
  await page.locator(".transcript-detail").getByText(/周五/).waitFor();
  assert.equal(await page.locator(".transcript-detail time").count(), 2);
  await shot("record");
});

test("合并转发按字节分段，保留换行与 Unicode，伪造格式按普通文本显示", async (t) => {
  const { page } = await screen(t);
  const result = await page.evaluate(async () => {
    const { pages, parseTranscript, heading } =
      await import("/src/lib/transcript.ts");
    const body = "群🙂<b>第一行</b>\n│ 下一行 & ".repeat(285);
    const pagesOut = pages([
      { author: "李工", time: "2026-12-26 01:02:03", body },
    ]);
    const data = pagesOut.map(
      (p, i) => heading(i + 1, pagesOut.length, true) + p,
    );
    const invalid = data[0] + "\n未引用的内容";
    return {
      split: data.length > 1,
      complete:
        data.map((s) => parseTranscript(s).entries[0].body).join("") === body,
      small: data.every((s) => new TextEncoder().encode(s).length <= 3100),
      invalid: parseTranscript(invalid),
    };
  });
  assert.deepEqual(result, {
    split: true,
    complete: true,
    small: true,
    invalid: null,
  });
});

test("多选支持反向 Shift 连选与 Esc，撤回后拒绝提交", async (t) => {
  const { page, menu, entry, click } = await screen(t);
  await menu(4);
  await entry("多选");
  await page.locator('.line[data-id="1"]').click({ modifiers: ["Shift"] });
  await page.getByText("已选 4 / 20").waitFor();
  await page.keyboard.press("Escape");
  await page.getByLabel("输入消息").waitFor();
  await menu(4);
  await entry("转发");
  await page.locator(".recipient-list").getByText("陈松").click();
  await page.evaluate(() => window.mockRecall(4));
  await click("确认转发");
  await page.getByText(/原消息已撤回或会话已切换/).waitFor();
  assert.equal(
    await page.evaluate(() =>
      window.calls.some((c) => c.cmd === "send_message"),
    ),
    false,
  );
});
