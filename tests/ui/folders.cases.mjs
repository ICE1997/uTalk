import test from "node:test";
import assert from "node:assert/strict";
import { screen } from "../support/screen.mjs";

test("单聊文件夹未就绪时可选择，通道就绪后只发送令牌，接收须手动选择", async (t) => {
  const { page, click, shot } = await screen(t);
  const button = page.getByRole("button", { name: "选择文件夹", exact: true });
  await page.evaluate(() => window.presence("media"));
  await page.getByLabel("联系人列表").getByText("李川").click();
  await page
    .locator('[title^="192.0.2.13:9012"]', { hasText: "内网通 · 192.0.2.13" })
    .waitFor();
  await button.click();
  await page.getByText(/18 项/).waitFor();
  assert.equal(
    await page.evaluate(() =>
      window.calls.some((c) =>
        ["send_composition", "enqueue_composition"].includes(c.cmd),
      ),
    ),
    false,
  );
  await page.evaluate(() =>
    window.presence("media", {
      folder_port: 49202,
      signature: "",
      status: "available",
      custom_avatar: false,
    }),
  );
  await page.getByText(/18 项/).waitFor();
  await click("发送");
  await page.waitForFunction(() =>
    window.calls.some((c) => c.cmd === "send_composition"),
  );
  const sent = await page.evaluate(
    () => window.calls.find((c) => c.cmd === "send_composition").args.draft,
  );
  assert.deepEqual(
    sent.parts.map((p) => p.token),
    ["folder-token"],
  );
  assert.equal(sent.peer.native_info.folder_port, 49202);
  await page.evaluate(() =>
    window.receiveNative("[文件夹] 资料.png", {
      uid: "dir-1",
      folder: true,
      file: { name: "资料.png", image: false, size: 1540096 },
      stage: "waiting",
      done: 0,
      outgoing: false,
      path: null,
    }),
  );
  await page.getByText("选目录").waitFor();
  assert.equal(
    await page.evaluate(() =>
      window.calls.some((c) => c.cmd === "accept_file"),
    ),
    false,
  );
  await shot("folder-receive");
  await page.setViewportSize({ width: 760, height: 510 });
  const card = page.locator(".file-card").last();
  assert(await card.evaluate((el) => el.scrollWidth <= el.clientWidth));
  await shot("folder-small");
  await click("选目录");
  await page.waitForFunction(() =>
    window.calls.some(
      (c) =>
        c.cmd === "accept_file" &&
        c.args.saveAs === true &&
        c.args.collision === "rename" &&
        c.args.uid === "dir-1",
    ),
  );
  await page.evaluate(() =>
    window.receiveNative("[文件夹] 进行中", {
      uid: "folder-copy",
      folder: true,
      file: { name: "进行中", image: false, size: 1540096 },
      stage: "transferring",
      done: 1024,
      items_done: 3,
      items: 9,
      outgoing: false,
      path: null,
    }),
  );
  await page.getByText(/3\/9 项/).waitFor();
  await click("暂停");
  await page.waitForFunction(() =>
    window.calls.some(
      (c) =>
        c.cmd === "pause_file" && c.args.uid === "folder-copy" && c.args.paused,
    ),
  );
  await page.evaluate(() => window.presence("media"));
  await button.click();
  await click("发送");
  await page.locator(".queued-line").getByText("等待文件夹通道").waitFor();
  assert.equal(
    await page.evaluate(
      () => window.calls.filter((c) => c.cmd === "send_composition").length,
    ),
    1,
  );
  await page.evaluate(() =>
    window.receiveNative("[文件夹] 中断", {
      uid: "dir-break",
      folder: true,
      file: { name: "中断", image: false, size: 1540096 },
      stage: "failed",
      done: 524288,
      retained: 524288,
      outgoing: false,
      path: null,
    }),
  );
  await page.getByText(/已保留 512 KB，重发后选原目录可续传/).waitFor();
  assert(await card.evaluate((el) => el.scrollWidth <= el.clientWidth));
  await shot("folder-resume");
  await page.evaluate(() =>
    window.receiveNative("[文件] 日报", {
      uid: "dir-restart",
      file: { name: "日报", image: false, size: 1540096 },
      stage: "cancelled",
      interrupted: true,
      done: 262144,
      retained: 262144,
      outgoing: false,
      path: null,
    }),
  );
  await page.getByText(/已保留 256 KB，重发后选原目录可续传/).waitFor();
  await page.evaluate(() =>
    window.receiveNative("[文件夹] 完成.png", {
      uid: "dir-2",
      folder: true,
      file: { name: "完成.png", image: false, size: 1540096 },
      stage: "completed",
      done: 1540096,
      resumed: 520192,
      outgoing: false,
      path: "out/完成.png",
    }),
  );
  await page.getByRole("button", { name: "显示文件夹位置" }).waitFor();
  await page.getByText("已续传 · 沿用 508 KB").waitFor();
  assert.equal(
    await page
      .locator(".file-card")
      .last()
      .getByRole("button", { name: "另存为" })
      .count(),
    0,
  );
  assert.equal(
    await page.evaluate(() =>
      window.calls.some((c) => c.cmd === "preview_image"),
    ),
    false,
  );
});

test("文件夹拖入仅预览，发送前不上传", async (t) => {
  const { page } = await screen(t);
  await page.evaluate(() =>
    window.presence("media", {
      folder_port: 49300,
      status: "available",
      signature: "",
      custom_avatar: false,
    }),
  );
  await page.getByLabel("联系人列表").getByText("李川").click();
  await page.getByRole("button", { name: "选择文件夹", exact: true }).waitFor();
  await page.locator(".messages").evaluate((el) => {
    const r = el.getBoundingClientRect();
    window.dropTest([
      (r.x + 40) * devicePixelRatio,
      (r.y + 36) * devicePixelRatio,
    ]);
  });
  await page.locator(".compose-attachment").getByText("设计资料").waitFor();
  assert.equal(
    await page.evaluate(() =>
      window.calls.some((c) => c.cmd === "send_composition"),
    ),
    false,
  );
});

test("重新上线后查看中断记录，收到同文件新邀请时收起提示", async (t) => {
  const { page, click } = await screen(t);
  const offer = (stage) =>
    page.evaluate((stage) => {
      const failed = stage === "failed";
      window.mockTransfer({
        id: failed ? 220 : 221,
        item: {
          uid: "resume-" + stage,
          file: { name: "图纸.zip", size: 524288, image: false },
          outgoing: false,
          done: 0,
          retained: failed ? 65536 : 0,
          stage,
          path: null,
        },
      });
    }, stage);
  await offer("failed");
  await click("查看中断记录");
  const dialog = page.getByRole("dialog");
  await dialog
    .getByRole("button", { name: "待处理 (1)", exact: true, pressed: true })
    .waitFor();
  await dialog.getByText("图纸.zip", { exact: true }).first().waitFor();
  await page.keyboard.press("Escape");
  await dialog.waitFor({ state: "hidden" });
  await offer("waiting");
  await page.getByText(/曾保留 64 KB/).waitFor();
  assert.equal(await page.getByText("查看中断记录").count(), 0);
  assert.equal(
    await page.evaluate(() =>
      window.calls.some((c) => c.cmd === "accept_file"),
    ),
    false,
  );
});

test("批量接收文件和文件夹，历史断点提示，跳过发送任务", async (t) => {
  const { page, click, shot } = await screen(t);
  await page.evaluate(() => {
    for (let i = 0; i < 4; i++) {
      window.mockTransfer({
        id: 71 + i,
        item: {
          uid: "pickup" + i,
          folder: i === 2,
          file: {
            name: i === 2 ? "原始资料" : "数据表.xlsx",
            size: 1048576,
            image: false,
          },
          done: 0,
          outgoing: i === 3,
          retained: i === 0 ? 65536 : 0,
          stage: i === 0 ? "failed" : "waiting",
          path: null,
        },
      });
    }
  });
  await page.getByText(/曾保留 64 KB/).waitFor();
  await click("文件传输");
  await page.getByLabel("选择 原始资料").check();
  const dialog = page.getByRole("dialog").first();
  await dialog.getByText(/全选（/).click();
  await click("批量接收");
  await page.getByText("接收（2）", { exact: true }).waitFor();
  await shot("bulk-accept");
  assert.equal(
    await page.evaluate(() =>
      window.calls.some((c) => c.cmd === "accept_file"),
    ),
    false,
  );
  await click("确认接收");
  await page.getByText("已处理 2 项").waitFor();
  assert.deepEqual(
    await page.evaluate(() =>
      window.calls
        .filter((c) => c.cmd === "accept_file")
        .map((c) => c.args.uid)
        .sort(),
    ),
    ["pickup1", "pickup2"],
  );
});

test("群发和转发文件夹只发给能接收文件夹的联系人", async (t) => {
  const { page, click, listMenu, shot, menu, entry } = await screen(t);
  await page.evaluate(() => window.presence("media"));
  await click("群聊");
  await listMenu();
  await click("群发消息");
  const dialog = page.getByRole("dialog");
  await dialog.locator(".room-row").filter({ hasText: "李川" }).click();
  await dialog.locator(".room-row").filter({ hasText: "陈松" }).click();
  await dialog.getByRole("button", { name: "文件夹", exact: true }).click();
  await dialog.getByRole("button", { name: /设计资料/ }).waitFor();
  const blocked = dialog.getByText(
    "部分联系人不能接收文件夹，移除文件夹或取消选择",
  );
  await blocked.waitFor();
  assert.ok(await dialog.getByRole("button", { name: "下一步" }).isDisabled());
  await shot("batch-folder");
  await dialog.locator(".room-row").filter({ hasText: "陈松" }).click();
  await blocked.waitFor({ state: "detached" });
  await click("下一步");
  await dialog.getByText(/设计资料 · 18 项/).waitFor();
  await click("确认群发");
  await page.waitForFunction(() =>
    window.calls.some((c) => c.cmd === "send_batch"),
  );
  const args = await page.evaluate(
    () => window.calls.find((c) => c.cmd === "send_batch").args,
  );
  assert.deepEqual(args.tokens, ["folder-token"]);
  assert.deepEqual(
    args.peers.map((p) => p.nick),
    ["李川"],
  );
  await click("完成");

  // A received folder can be forwarded, but only to 李川.
  await click("会话");
  await page.getByText("林清", { exact: true }).first().click();
  await page.evaluate(() =>
    window.mockTransfer({
      id: 90,
      item: {
        uid: "folder-in",
        folder: true,
        file: { name: "收到的资料", size: 4096, image: false },
        stage: "completed",
        done: 4096,
        outgoing: false,
        path: "D:/Files/收到的资料",
      },
    }),
  );
  await page.locator('.line[data-id="90"]').getByText("收到的资料").waitFor();
  await menu(90);
  await entry("转发");
  const forward = page.getByRole("dialog");
  await forward.getByText("李川").waitFor();
  assert.equal(await forward.getByText("陈松").count(), 0);
  assert.equal(await forward.getByText("绘图小组").count(), 0);
  await forward.getByText("李川").click();
  await click("确认转发");
  await page.waitForFunction(() =>
    window.calls.some((c) => c.cmd === "forward_direct"),
  );
  const plan = await page.evaluate(
    () => window.calls.find((c) => c.cmd === "forward_direct").args.plan,
  );
  assert.deepEqual(plan.items, [{ ids: [90], text: undefined }]);
});

test("uTalk 群可发送文件夹，收到的文件夹可转发到群", async (t) => {
  const { page, click, menu, entry } = await screen(t);
  const button = page.getByRole("button", { name: "选择文件夹", exact: true });
  await page.evaluate(() => window.invite());
  await click("群聊");
  await page.getByText("绘图小组").click();
  assert.equal(await button.count(), 0);
  await click("查看邀请");
  await click("接受邀请");
  await page.getByLabel("输入消息").waitFor();
  await button.click();
  await page.getByText(/18 项/).waitFor();
  await click("发送");
  await page.waitForFunction(() =>
    window.calls.some((c) => c.cmd === "send_composition"),
  );
  const draft = await page.evaluate(
    () => window.calls.find((c) => c.cmd === "send_composition").args.draft,
  );
  assert.ok(draft.room?.id);
  assert.deepEqual(
    draft.parts.map((p) => p.token),
    ["folder-token"],
  );

  await click("会话");
  await page.getByText("林清", { exact: true }).first().click();
  await page.evaluate(() =>
    window.mockTransfer({
      id: 91,
      item: {
        uid: "folder-in",
        folder: true,
        file: { name: "收到的资料", size: 4096, image: false },
        stage: "completed",
        done: 4096,
        outgoing: false,
        path: "D:/Files/收到的资料",
      },
    }),
  );
  await page.locator('.line[data-id="91"]').getByText("收到的资料").waitFor();
  await menu(91);
  await entry("转发");
  const forward = page.getByRole("dialog");
  await forward.getByText("绘图小组").click();
  await click("确认转发");
  await page.waitForFunction(() =>
    window.calls.some((c) => c.cmd === "forward_file"),
  );
  const call = await page.evaluate(
    () => window.calls.find((c) => c.cmd === "forward_file").args,
  );
  assert.equal(call.id, 91);
  assert.ok(call.room?.id);
});
