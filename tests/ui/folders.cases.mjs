import test from "node:test";
import assert from "node:assert/strict";
import { screen } from "../support/screen.mjs";

test("单聊文件夹未就绪时可编辑但不直发，通道就绪后只发送令牌，接收须手动选择", async (t) => {
  const { page, click, shot } = await screen(t);
  const button = page.getByRole("button", { name: "选择文件夹", exact: true });
  await page.evaluate(() => window.presence("media"));
  await page.getByLabel("联系人列表").getByText("李川").click();
  await page.getByRole("button", { name: "发消息", exact: true }).click();
  await page
    .locator('[title^="192.0.2.13:9012"]', { hasText: "内网通 · 192.0.2.13" })
    .waitFor();
  await button.click();
  await page.getByText(/文件夹 · 18 项/).waitFor();
  await click("发送");
  await page
    .getByRole("dialog")
    .getByText(/附件待发/)
    .waitFor();
  await click("返回编辑");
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
  await page.getByText(/文件夹 · 18 项/).waitFor();
  await click("发送");
  await page.getByText(/包含隐藏文件|包括隐藏文件/).waitFor();
  await shot("folder-confirm");
  await click("返回编辑");
  assert.equal(
    await page.evaluate(() =>
      window.calls.some((c) => c.cmd === "send_composition"),
    ),
    false,
  );
  await click("发送");
  await click("确认发送");
  await page.getByRole("dialog").waitFor({ state: "hidden" });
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
  const collision = card.getByLabel("同名处理");
  assert.equal(await collision.inputValue(), "rename");
  assert.equal(await collision.locator("option[value=replace]").count(), 0);
  await collision.selectOption("skip");
  await click("选目录");
  await page.waitForFunction(() =>
    window.calls.some(
      (c) =>
        c.cmd === "accept_file" &&
        c.args.saveAs === true &&
        c.args.collision === "skip" &&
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
  await page
    .getByRole("dialog")
    .getByText(/附件待发/)
    .waitFor();
  await click("确认发送");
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
  await page
    .getByText(/已保留 512 KB，重发后选原目录，校验通过后续传/)
    .waitFor();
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
  await page
    .getByText(/已保留 256 KB，重发后选原目录，校验通过后续传/)
    .waitFor();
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
  await page.getByRole("button", { name: "发消息", exact: true }).click();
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
