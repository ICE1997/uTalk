import test from "node:test";
import assert from "node:assert/strict";
import { screen } from "../support/screen.mjs";

test("创建群聊、隔离旧端、提及、引用、回执、撤回和更名", async (t) => {
  const { page, click, entry, menu, shot, edit, listMenu } = await screen(t);
  await click("群聊");
  await click("创建群聊");
  const dialog = page.getByRole("dialog");
  await dialog.getByLabel("群名称").fill("设计评审");
  assert.equal(await dialog.getByText("陈松").count(), 0);
  await dialog.getByText("林清").click();
  await dialog.getByLabel("群公告").fill("周五 15:00 评审，请提前上传终稿。");
  await shot("create");
  await dialog.getByRole("button", { name: /^创建 · \d+ 人$/ }).click();
  await page.getByText("@我", { exact: true }).waitFor();
  await menu(10);
  await entry("引用");
  await click("提及成员");
  await dialog.getByText("@林清").click();
  await edit.press("End");
  await edit.pressSequentially("好的，三点前发。");
  await click("发送");
  await page.getByText("已送达 1/1").waitFor();
  const post = await page.evaluate(
    () => window.calls.find((c) => c.cmd === "post_room").args,
  );
  assert.deepEqual(post.mentions, ["a".repeat(32)]);
  assert.equal(post.reply, 10);
  await shot("room");
  await page.setViewportSize({ width: 1280, height: 800 });
  await click("切换群成员侧栏");
  const roster = page.getByLabel("群成员列表", { exact: true });
  await roster.getByText("林清").first().waitFor();
  await page.getByLabel("筛选侧栏群成员").fill("不存在的人");
  await roster.getByText("没有匹配的群成员").waitFor();
  await page.getByLabel("筛选侧栏群成员").clear();
  await shot("roster");
  await click("切换群成员侧栏");
  await page.setViewportSize({ width: 1080, height: 720 });
  await page.getByText("已送达 1/1").click();
  await dialog.getByText("成员送达情况").waitFor();
  await page.keyboard.press("Escape");
  await menu(11);
  await entry("撤回");
  await click("确认撤回");
  await page.locator(".recalled").waitFor();
  await click("群成员与管理");
  await dialog.getByText("管理群聊与邀请成员").waitFor();
  await shot("panel");
  await click("管理群聊与邀请成员");
  await dialog.getByLabel("群名称").fill("设计小组");
  await click("下一步");
  await click("保存更改");
  await page.locator(".conversation h2").getByText("设计小组").waitFor();
});

test("群发混选在线和离线收件人，图片和文字可在原单聊独立取消", async (t) => {
  const { page, click, listMenu } = await screen(t);
  await page.evaluate(() => {
    window.peerOffline("a");
    window.pickImage = true;
  });
  await click("群聊");
  await listMenu();
  await click("群发消息");
  const dialog = page.getByRole("dialog");
  await dialog
    .locator(".room-row")
    .filter({ hasText: "林清" })
    .filter({ hasText: "离线" })
    .click();
  await dialog.locator(".room-row").filter({ hasText: "陈松" }).click();
  await dialog.getByLabel("群发文字").fill("附件稍后查看");
  await click("选择群发文件");
  await dialog.getByLabel(/作为图片发送/).check();
  await click("下一步");
  await dialog.getByText(/林清.*待发/).waitFor();
  await click("确认群发");
  await dialog.getByText("已加入待发 2 项").waitFor();
  await dialog.getByText(/已送达 2 \/ 2/).waitFor();
  const args = await page.evaluate(
    () => window.calls.find((c) => c.cmd === "send_batch").args,
  );
  assert.deepEqual(args.options.routes, [{ key: "a", wait: true }, null]);
  assert.deepEqual(args.options.pictures, ["photo-token"]);
  await click("完成");
  await click("会话");
  await page.getByText("林清", { exact: true }).first().click();
  const queued = page.locator(".queued-line");
  await queued.getByText("附件稍后查看").waitFor();
  assert.equal(await queued.count(), 2);
  await queued.first().getByRole("button", { name: "取消待发消息" }).click();
  await queued.getByText("附件稍后查看").waitFor({ state: "detached" });
  assert.equal(await queued.count(), 1);
});

test("分组群发先确认，发送给内网通和 uTalk 的文件使用选择凭据", async (t) => {
  const { page, click, shot, listMenu } = await screen(t);
  await click("群聊");
  await listMenu();
  await click("群发消息");
  const dialog = page.getByRole("dialog");
  const filter = dialog.getByLabel("按分组选择");
  await filter.selectOption({ label: "研发" });
  await click("全选");
  await filter.selectOption({ label: "全部分组" });
  await click("全选");
  await dialog.getByLabel("群发文字").fill("请确认本周排期。");
  await click("选择群发文件");
  await click("下一步");
  await shot("batch");
  assert.equal(
    await page.evaluate(
      () => window.calls.filter((c) => c.cmd === "send_batch").length,
    ),
    0,
  );
  await click("确认群发");
  await dialog.getByText("群发结果").waitFor();
  await dialog.getByText(/已送达 2 \/ 2/).waitFor();
  await dialog.getByText(/失败或未确认 1/).waitFor();
  const args = await page.evaluate(
    () => window.calls.find((c) => c.cmd === "send_batch").args,
  );
  assert.deepEqual(
    args.peers.map((p) => p.client),
    ["内网通", "IPMsg"],
  );
  assert.deepEqual(args.tokens, ["picked"]);
  await page.evaluate(() => {
    window.mcpMessage(77, "请确认本周排期。");
    window.batchEvents[1].receipt();
    window.batchEvents[1].file("completed");
  });
  assert.equal(await dialog.getByText(/已送达 2 \/ 2/).count(), 1);
  await click("完成");
});

test("群发按批次核对同文和同名附件，乱序、重复或失败不串单", async (t) => {
  const { page, click, listMenu } = await screen(t);
  await page.evaluate(() => (window.holdBatch = true));
  await click("群聊");
  const dialog = page.getByRole("dialog");
  async function submit() {
    await listMenu();
    await click("群发消息");
    await dialog.getByText("林清").click();
    await dialog.getByLabel("群发文字").fill("进度");
    await click("选择群发文件");
    await click("下一步");
    await click("确认群发");
    await dialog.getByText(/已送达 0 \/ 2/).waitFor();
  }
  await submit();
  await click("完成");
  await submit();
  await page.evaluate(() => {
    const [first, second] = window.batchEvents;
    first.receipt();
    first.file("completed");
    window.mcpMessage(78, "进度");
    window.mockTransfer({
      id: 79,
      item: {
        uid: "other",
        outgoing: true,
        file: { name: "排期.xlsx", size: 10, image: false },
        stage: "completed",
        done: 10,
      },
    });
    second.file("completed");
    second.file("completed");
    second.file("transferring");
  });
  await dialog.getByText(/已送达 1 \/ 2/).waitFor();
  await page.evaluate(() => {
    window.batchEvents[1].receipt(false);
    window.batchEvents[1].receipt(false);
  });
  await dialog.getByText(/失败或未确认 1/).waitFor();
  assert.equal(await dialog.getByText(/已送达 1 \/ 2/).count(), 1);
  await click("完成");
  await page.evaluate(() => (window.batchFileError = "文件已移动"));
  await submit();
  await dialog.getByText("文件已移动").waitFor();
  await page.evaluate(() => {
    window.batchEvents[2].file("completed");
    window.batchEvents[2].receipt();
  });
  await dialog.getByText(/已送达 1 \/ 2/).waitFor();
  await dialog.getByText(/失败或未确认 1/).waitFor();
  await click("完成");
});

test("被邀请人确认加入和退出群聊", async (t) => {
  const { page, click, listMenu } = await screen(t);
  await page.evaluate(() => window.invite());
  await click("群聊");
  await page.getByText("绘图小组").click();
  await click("查看邀请");
  await click("接受邀请");
  await page.getByLabel("输入消息").waitFor();
  await click("群成员与管理");
  await click("退出群聊");
  await click("确认退出群聊");
  await page.locator(".offline-panel").getByText("已退出").waitFor();
});

test("小窗口可选择成员并取消创建，未发出邀请", async (t) => {
  const { page, click, shot, listMenu } = await screen(t);
  await page.setViewportSize({ width: 760, height: 510 });
  await click("群聊");
  await click("创建群聊");
  const dialog = page.getByRole("dialog");
  await dialog.getByLabel("群名称").fill("新项目");
  await dialog.getByText("林清").click();
  await shot("small-room");
  assert(await dialog.evaluate((el) => el.scrollWidth <= el.clientWidth + 1));
  await click("取消");
  assert(
    !(await page.evaluate(() =>
      window.calls.some((c) => c.cmd === "edit_room"),
    )),
  );
});

test("群文字按次开启自动补发，成员详情仅向勾选成员重试", async (t) => {
  const { page, click, edit, listMenu } = await screen(t);
  await page.evaluate(() => {
    window.testOfflineText = true;
  });
  await click("群聊");
  await click("创建群聊");
  const dialog = page.getByRole("dialog");
  await dialog.getByLabel("群名称").fill("设计评审");
  await dialog.getByText("林清").click();
  await dialog.getByRole("button", { name: /^创建 · \d+ 人$/ }).click();
  await page.getByText("@我", { exact: true }).waitFor();
  await edit.fill("请周五反馈。");
  const automatic = page.getByRole("checkbox", { name: /仅本条群文字/ });
  assert.equal(await automatic.isChecked(), false);
  await automatic.check();
  await click("发送");
  await page.getByText("已送达 0/1").click();
  await dialog.getByText(/等待上线 · .*自动补发/).waitFor();
  assert.equal(
    await page.evaluate(
      () => window.calls.find((c) => c.cmd === "post_room").args.automatic,
    ),
    true,
  );
  await dialog.getByLabel("选择补发成员 林清").check();
  await click("补发给所选成员");
  assert.equal(
    await page.evaluate(() =>
      window.calls.some((c) => c.cmd === "retry_room_text"),
    ),
    false,
  );
  await click("确认补发");
  await page.waitForFunction(() => window.roomTasks.length === 0);
  assert.deepEqual(
    await page.evaluate(
      () => window.calls.find((c) => c.cmd === "retry_room_text").args.members,
    ),
    ["a".repeat(32)],
  );
  await page.keyboard.press("Escape");
  await edit.fill("新的草稿");
  assert.equal(await automatic.isChecked(), false);
});

test("从待处理会话进入原生群，停止未确认文字补发，不影响单聊和其他成员", async (t) => {
  const { page, click, listMenu } = await screen(t);
  const key = await page.evaluate(() => {
    window.outbox = [{ key: "a", id: 91, body: "单聊任务", state: "manual" }];
    return window.pendingGroup();
  });
  await click("会话");
  await listMenu();
  await click("只看待处理");
  await page.getByLabel("最近会话").getByText("绘图小组").click();
  await click("已发送 0/2");
  const list = page.getByLabel("群文字补发");
  await list.getByText("未确认 · 仅手动重试").waitFor();
  assert.equal(await list.getByText("单聊任务").count(), 0);
  await list.getByLabel("选择补发成员 林清").check();
  await click("停止补发");
  await click("确认停止补发");
  await page.waitForFunction(() => window.roomTasks.length === 1);
  assert.deepEqual(
    await page.evaluate(
      () => window.calls.find((c) => c.cmd === "cancel_room_text").args,
    ),
    { key, id: 91, members: ["a".repeat(32)] },
  );
  assert.deepEqual(
    await page.evaluate(() => [
      window.roomTasks[0].nick,
      window.outbox[0].body,
    ]),
    ["陈松", "单聊任务"],
  );
});
