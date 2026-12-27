import test from "node:test";
import assert from "node:assert/strict";
import { screen } from "../support/screen.mjs";

test("长会话只刷新文件进度，滚动回看与暂停、完成仍反映最新状态", async (t) => {
  const { page, edit } = await screen(t);
  await edit.fill("输入中的草稿");
  await page.evaluate(async () => {
    const { useSession } = await import("/src/stores/session.ts");
    const messages = Array.from({ length: 600 }, (_, i) => ({
      id: 1000 + i,
      text: "历史记录 " + i,
      packet: String(i),
      status: "delivered",
      at: 1700000000000 + i * 3000,
    }));
    useSession.setState({ page: { messages, more: false } });
    window.sample = {
      uid: "progress",
      file: { name: "计划.bin", size: 1048576, image: false },
      done: 0,
      stage: "transferring",
      outgoing: true,
      path: null,
      detail: null,
    };
    window.mockTransfer({ id: 1601, item: window.sample });
  });
  const card = page.locator('.line[data-id="1601"]');
  await card.getByText("发送中 0%").waitFor();
  const invalidations = await page.evaluate(async () => {
    const { useSession } = await import("/src/stores/session.ts");
    const counts = { list: 0, history: 0 };
    const stop = useSession.subscribe((next, old) => {
      if (next.page !== old.page) counts.history++;
      if (next.peers !== old.peers) counts.list++;
    });
    for (let i = 1; i <= 40; i++)
      window.mockProgress({ ...window.sample, done: i * 20480 });
    stop();
    return counts;
  });
  assert.deepEqual(invalidations, { list: 0, history: 0 });
  await card.getByText("发送中 78%").waitFor();
  assert.match(await edit.innerText(), /输入中的草稿/);
  await page.evaluate(() =>
    window.mockProgress({ ...window.sample, done: 819200, paused: true }),
  );
  await card.getByText("已暂停 78%").waitFor();
  const viewport = page.locator(".messages");
  await viewport.evaluate((el) => {
    el.scrollTop = 0;
  });
  await page.locator('.line[data-id="1000"]').getByText("历史记录 0").waitFor();
  await page.evaluate(() =>
    window.mockProgress({
      ...window.sample,
      done: 1048576,
      stage: "completed",
    }),
  );
  await viewport.evaluate((el) => {
    el.scrollTop = el.scrollHeight;
  });
  await card.getByText("已发送", { exact: true }).waitFor();
  assert.equal(await card.getByRole("button", { name: "暂停" }).count(), 0);
});

test("传输中心调速、批量操作和恢复确认，不再提供断点管理", async (t) => {
  const { page, click, shot } = await screen(t);
  await page.evaluate(() => {
    const tasks = [
      "transferring",
      "transferring",
      "cancelled",
      "completed",
      "failed",
      "transferring",
    ].map((stage, i) => ({
      key: "a",
      id: 100 + i,
      at: Date.now() - i * 1500,
      item: {
        uid: "tx" + i,
        file: { name: "会议资料" + i + ".bin", size: 1048576, image: false },
        done: stage === "completed" ? 1048576 : 524288,
        elapsed_ms: 2000,
        bps: 262144,
        paused: i === 1,
        stage,
        outgoing: i === 2 || i === 4,
        interrupted: i === 2,
        path: null,
      },
    }));
    for (const row of tasks)
      if (row.item.stage === "transferring") window.mockTransfer(row);
    window.activeTransfer = tasks[0].item;
    window.tasks = tasks.filter((row) => row.item.stage !== "transferring");
  });
  await click("文件传输");
  const dialog = page.getByRole("dialog").first();
  await dialog.getByRole("button", { name: "进行中 (3)" }).waitFor();
  assert.equal(
    await dialog.getByRole("button", { name: /断点管理|临时文件/ }).count(),
    0,
  );
  await dialog.getByText(/平均 512 KB\/s · 完整传输/).waitFor();
  await dialog.getByRole("img", { name: "最近 45 秒实时传输速度" }).waitFor();
  await dialog.getByText("接收 512 KB/s").waitFor();
  await page.evaluate(() =>
    window.mockProgress({ ...window.activeTransfer, bps: 524288 }),
  );
  await dialog.getByText("接收 768 KB/s").waitFor();
  const download = dialog.locator(".traffic polyline").last();
  await download.waitFor();
  const points = (await download.getAttribute("points")).split(" ");
  assert.ok(points.length >= 2);
  assert.ok(new Set(points.map((point) => point.split(",")[1])).size >= 2);
  await shot("transfers");
  await page.evaluate(() => window.mockRecall(103));
  await dialog.getByText("会议资料3.bin").waitFor({ state: "hidden" });
  await click("传输设置");
  await page.getByLabel("最大并发任务").selectOption("4");
  assert.equal(
    await page.getByRole("button", { name: /断点管理|临时文件/ }).count(),
    0,
  );
  await page.getByLabel("下载限速").fill("8");
  await click("保存传输设置");
  await page.getByText(/限速请输入/).waitFor();
  await page.getByLabel("下载限速").fill("256");
  await shot("limits");
  await click("保存传输设置");
  await page.getByLabel("下载限速").waitFor({ state: "hidden" });
  assert.deepEqual(await page.evaluate(() => window.limits), {
    parallel: 4,
    uploadKib: 0,
    downloadKib: 256,
  });
  await click("恢复中断任务（1）");
  await page.getByRole("button", { name: "确认恢复中断任务" }).waitFor();
  assert.equal(
    await page.evaluate(() => window.calls.some((c) => c.cmd === "retry_file")),
    false,
  );
  await click("确认恢复中断任务");
  await page.getByText("已处理 1 项", { exact: true }).waitFor();
  assert.deepEqual(
    await page.evaluate(() =>
      window.calls.filter((c) => c.cmd === "retry_file").map((c) => c.args.uid),
    ),
    ["tx2"],
  );
  await click("批量操作");
  await page.getByLabel("全选（0）").check();
  await page.setViewportSize({ width: 760, height: 510 });
  await shot("batch-transfers");
  assert.ok(await dialog.evaluate((el) => el.scrollWidth <= el.clientWidth));
  await click("批量暂停");
  await page.getByText("已处理 2 项", { exact: true }).waitFor();
  assert.deepEqual(
    (
      await page.evaluate(() =>
        window.calls
          .filter((c) => c.cmd === "pause_file")
          .map((c) => c.args.uid),
      )
    ).sort(),
    ["tx0", "tx5"],
  );
  await click("批量操作");
  await page.getByLabel("选择 会议资料1.bin").check();
  await click("批量继续");
  await page.getByText("已处理 1 项", { exact: true }).waitFor();
  assert.equal(
    await page.evaluate(
      () =>
        window.calls.filter((c) => c.cmd === "pause_file").at(-1).args.paused,
    ),
    false,
  );
  await click("批量操作");
  await page.getByLabel("选择 会议资料0.bin").check();
  await click("批量取消任务");
  await click("确认取消任务");
  assert.equal(
    await page.evaluate(
      () => window.calls.filter((c) => c.cmd === "cancel_file").length,
    ),
    1,
  );
});

test("传输中心逐人筛选、恢复、限速、优先传输和离线附件", async (t) => {
  const { page, click, shot } = await screen(t);
  await page.evaluate(() => {
    window.groupTransfer();
    window.mockTransfer({
      id: 248,
      item: {
        uid: "priority",
        stage: "queued",
        file: { name: "待传报告.pdf", size: 524288 },
        outgoing: true,
        done: 0,
      },
    });
    window.outbox = [
      {
        key: "a",
        id: 78,
        state: "waiting",
        body: "离线资料",
        file: { items: 4, size: 512, attempts: 0 },
      },
      { key: "a", id: 79, state: "waiting", body: "只在会话中显示的文字" },
    ];
  });
  await click("文件传输");
  const dialog = page.getByRole("dialog").first();
  await dialog.getByText("离线资料", { exact: true }).waitFor();
  assert.equal(await dialog.getByText("只在会话中显示的文字").count(), 0);
  await dialog.getByText("1 人等待上线").waitFor();
  await dialog.getByText("发送 128 KB/s").waitFor();
  await shot("group-queue");
  await click("优先传输");
  assert.deepEqual(
    await page.evaluate(
      () => window.calls.find((c) => c.cmd === "tune_transfer").args,
    ),
    { uid: "priority", rate: null, first: true },
  );
  await click("已发送 1/6");
  await page.getByText(/约剩 6 秒/).waitFor();
  await page
    .getByRole("dialog")
    .last()
    .getByRole("button", { name: "单项限速" })
    .click();
  const input = page.getByLabel("速度上限（KiB/s）");
  await input.fill("8");
  assert.ok(await page.getByRole("button", { name: "应用限速" }).isDisabled());
  await input.fill("256");
  await click("应用限速");
  await input.waitFor({ state: "hidden" });
  await page.waitForFunction(
    () => document.activeElement?.title === "设置单项限速",
  );
  assert.deepEqual(
    await page.evaluate(
      () => window.calls.filter((c) => c.cmd === "tune_transfer").at(-1).args,
    ),
    { uid: "member2", rate: 256, first: false },
  );
  await page.keyboard.press("Escape");
  await page.waitForFunction(() =>
    document.activeElement?.classList.contains("delivery-button"),
  );
  await click("全部暂停");
  await dialog.getByText("已处理 1 项", { exact: true }).waitFor();
  assert.deepEqual(
    await page.evaluate(() =>
      window.calls.filter((c) => c.cmd === "pause_file").map((c) => c.args.uid),
    ),
    ["member2"],
  );
  await click("已完成");
  assert.equal(await dialog.getByText("项目资料.zip").count(), 0);
  await click("等待上线");
  await dialog.getByText("离线资料", { exact: true }).waitFor();
  await click("取消等待任务");
  await page.getByText("仅处理 小周").waitFor();
  await click("确认取消任务");
  await dialog.getByText("已处理 1 项", { exact: true }).waitFor();
  assert.deepEqual(
    await page.evaluate(() =>
      window.calls
        .filter((c) => c.cmd === "cancel_group_job")
        .map((c) => c.args),
    ),
    [{ uid: "member0", recipient: "member1" }],
  );
  await click("取消待发");
  await click("确认移除");
  await dialog
    .getByText("离线资料", { exact: true })
    .waitFor({ state: "hidden" });
  await click("已中断");
  await click("恢复中断任务（1）");
  await page.getByText("仅处理 小赵").waitFor();
  await click("确认恢复中断任务");
  await dialog.getByText("已处理 1 项", { exact: true }).waitFor();
  assert.deepEqual(
    await page.evaluate(
      () => window.calls.find((c) => c.cmd === "retry_group_batch").args,
    ),
    { uid: "member0", recipients: ["member3"], interruptedOnly: true },
  );
  await click("失败");
  await click("重试失败任务");
  await page.getByText("仅处理 小王").waitFor();
  await click("确认重试");
  await dialog.getByText("已处理 1 项", { exact: true }).waitFor();
  assert.deepEqual(
    await page.evaluate(
      () =>
        window.calls.filter((c) => c.cmd === "retry_group_batch").at(-1).args
          .recipients,
    ),
    ["member4"],
  );
  await page.setViewportSize({ width: 760, height: 510 });
  assert.ok(
    await dialog.evaluate(
      (el) =>
        el.scrollWidth <= el.clientWidth + 1 &&
        el.scrollHeight <= el.clientHeight + 1,
    ),
  );
  await shot("group-queue-small");
});
