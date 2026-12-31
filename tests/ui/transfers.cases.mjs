import test from "node:test";
import assert from "node:assert/strict";
import { screen } from "../support/screen.mjs";
import cases from "../fixtures/file-status.json" with { type: "json" };

test("群成员和单聊文件与 SQLite 分页使用同一套分类样本", async (t) => {
  const { page, listMenu } = await screen(t);
  const statuses = await page.evaluate(async (rows) => {
    const { transferStatus } = await import("/src/lib/transferStatus.ts");
    return rows.map((row) => {
      const deliveries = row.members?.map((status, i) => ({
        status,
        uid: String(i),
        individual: !row.shared,
      }));
      deliveries?.push({ status: "failed", uid: null });
      return transferStatus(
        {
          key: row.members ? "room:test" : "direct",
          item: {
            stage: row.stage,
            outgoing: row.outgoing,
            done: 0,
            file: { image: row.image },
            image_acknowledged: row.ack,
            interrupted: row.interrupted,
            outbox_managed: row.managed,
            group_share: row.members && {
              durable: true,
              auto_until: row.until,
            },
          },
          details: deliveries && { deliveries },
        },
        Date.now(),
      );
    });
  }, cases);
  assert.deepEqual(
    statuses,
    cases.map((r) => r.tab),
  );
});

test("文件角标只计进行中卡片，收到图片回执、撤回和重新加载后同步更新", async (t) => {
  const { page, click } = await screen(t);
  const badge = page.locator('[aria-label="文件传输"] .nav-count');
  await page.evaluate(() => {
    window.photo = {
      uid: "photo",
      file: { name: "回执.png", size: 1024, image: true },
      outgoing: true,
      stage: "waiting",
      done: 0,
    };
    window.mockTransfer({ id: 451, item: window.photo });
    window.mockTransfer({
      id: 452,
      item: { ...window.photo, uid: "queued", stage: "queued" },
    });
  });
  await badge.getByText("2", { exact: true }).waitFor();
  await page.evaluate(() =>
    window.mockProgress({ ...window.photo, image_acknowledged: true }),
  );
  await badge.getByText("1", { exact: true }).waitFor();
  await page.evaluate(() => window.mockRecall(452));
  await badge.waitFor({ state: "hidden" });
  await page.evaluate(async () => {
    const { reloadHistory, useSession } =
      await import("/src/stores/session.ts");
    const { transferApi } = await import("/src/api/transfers.ts");
    const [photo] = useSession.getState().transfers;
    transferApi.recent = async () => [
      photo,
      {
        ...photo,
        id: 453,
        item: { ...window.photo, uid: "in", outgoing: false },
      },
    ];
    await reloadHistory();
  });
  assert.equal(await badge.count(), 0);
  await click("文件传输");
  await click("待处理 (1)");
  await click("已完成");
  await page.getByRole("dialog").getByText("回执.png").waitFor();
});

test("托管旧中断不提示异常，同名独立失败仍能在文件页查到", async (t) => {
  const { page, click } = await screen(t);
  await click("会话");
  const attention = (n) =>
    page.getByRole("button", {
      name: n ? `待处理 (${n})` : "待处理",
      exact: true,
    });
  await page.evaluate(() => {
    window.partial = {
      uid: "partial",
      file: { name: "同名.zip", size: 1024 },
      outgoing: true,
      stage: "cancelled",
      done: 128,
      interrupted: true,
      outbox_managed: true,
    };
    window.mockTransfer({ id: 461, item: window.partial });
    window.mockTransfer({
      id: 462,
      item: {
        uid: "new",
        file: window.partial.file,
        outgoing: true,
        stage: "completed",
        done: 1024,
      },
    });
  });
  await page.locator('.line[data-id="462"]').waitFor();
  await page.evaluate(() =>
    window.mockTransfer({
      id: 463,
      item: { ...window.partial, uid: "separate", outbox_managed: false },
    }),
  );
  // Only the separate failure counts; the managed interruption does not.
  await click("文件传输");
  await attention(1).click();
  await page.getByRole("dialog").getByText("同名.zip").waitFor();
  await page.evaluate(() => window.mockRecall(463));
  await attention(0).waitFor();
});

test("群文件按整张卡片计数，自动重邀过期后无需新事件即可提示处理", async (t) => {
  const { page, click } = await screen(t);
  await page.clock.install();
  await click("会话");
  const badge = page.locator('[aria-label="文件传输"] .nav-count');
  await page.evaluate(() => window.groupTransfer());
  await page.locator(".file-card").first().waitFor();
  assert.equal(await badge.count(), 0);
  await page.evaluate(async () => {
    const { useSession } = await import("/src/stores/session.ts");
    const [row] = useSession.getState().transfers;
    const group_share = {
      ...row.item.group_share,
      auto_until: Math.floor(Date.now() / 1000) + 60,
    };
    // 部分成员已完成，另外两人等待自动重邀。
    const deliveries = row.details.deliveries.filter((d) =>
      ["delivered", "offline", "interrupted"].includes(d.status),
    );
    useSession.setState({
      transfers: [
        {
          ...row,
          item: { ...row.item, group_share },
          details: { ...row.details, deliveries },
        },
      ],
    });
  });
  await badge.getByText("1", { exact: true }).waitFor();
  await page.clock.fastForward(61000);
  await badge.waitFor({ state: "hidden" });
});

test("长会话只刷新文件进度，滚动回看与暂停、完成仍反映最新状态", async (t) => {
  const { page, edit, listMenu } = await screen(t);
  await edit.fill("输入中的草稿");
  await page.evaluate(async () => {
    const { useView } = await import("/src/stores/session.ts");
    const messages = Array.from({ length: 600 }, (_, i) => ({
      id: 1000 + i,
      text: "历史记录 " + i,
      packet: String(i),
      status: "delivered",
      at: 1700000000000 + i * 3000,
    }));
    useView.setState({ page: { messages, more: false } });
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
    const { useSession, useView } = await import("/src/stores/session.ts");
    const counts = { list: 0, history: 0 };
    const stopView = useView.subscribe((next, old) => {
      if (next.page !== old.page) counts.history++;
    });
    const stop = useSession.subscribe((next, old) => {
      if (next.peers !== old.peers) counts.list++;
    });
    for (let i = 1; i <= 40; i++)
      window.mockProgress({ ...window.sample, done: i * 20480 });
    stop();
    stopView();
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
  await card.getByRole("img", { name: "已发送" }).waitFor();
  assert.equal(await card.getByRole("button", { name: "暂停" }).count(), 0);
});

test("传输中心调速、批量操作和恢复确认，不再提供断点管理", async (t) => {
  const { page, click, shot, listMenu } = await screen(t);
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
  await dialog.getByText("会议资料3.bin").waitFor();
  assert.equal(await dialog.getByText(/平均 .*\/s/).count(), 0);
  assert.equal(
    await dialog.getByRole("group", { name: "批量操作" }).count(),
    0,
  );
  assert.deepEqual(
    await dialog
      .getByRole("group", { name: "传输状态" })
      .getByRole("button")
      .allTextContents(),
    ["全部", "进行中 (3)", "待处理 (2)", "已完成"],
  );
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
  await click("保存");
  await page.getByText(/限速须为/).waitFor();
  await page.getByLabel("下载限速").fill("256");
  await shot("limits");
  await click("保存");
  await page.getByLabel("下载限速").waitFor({ state: "hidden" });
  assert.deepEqual(await page.evaluate(() => window.limits), {
    parallel: 4,
    uploadKib: 0,
    downloadKib: 256,
    activeSend: true,
  });
  await page.getByLabel("选择 会议资料2.bin").check();
  await click("批量恢复中断任务");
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
  await page.getByLabel("选择 会议资料0.bin").check();
  await page.getByLabel("全选（1）").check();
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
  const { page, click, shot, listMenu } = await screen(t);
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
  await dialog.getByText("3 人需处理").waitFor();
  await dialog.getByText("发送 128 KB/s").waitFor();
  await shot("group-queue");
  await click("优先传输");
  assert.deepEqual(
    await page.evaluate(
      () => window.calls.find((c) => c.cmd === "tune_transfer").args,
    ),
    { uid: "priority", rate: null, first: true },
  );
  // WebKit never focuses a clicked button, so the focus checks below use the
  // keyboard.
  await page.getByRole("button", { name: "已发送 1/6" }).focus();
  await page.keyboard.press("Enter");
  await page.getByText(/约剩 6 秒/).waitFor();
  const limit = page
    .getByRole("dialog")
    .last()
    .getByRole("button", { name: "单项限速" });
  await limit.focus();
  await page.keyboard.press("Enter");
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
  const group = dialog.getByLabel("选择 项目资料.zip");
  await group.check();
  await click("批量暂停");
  await dialog.getByText("已处理 1 项", { exact: true }).waitFor();
  assert.deepEqual(
    await page.evaluate(() =>
      window.calls.filter((c) => c.cmd === "pause_file").map((c) => c.args.uid),
    ),
    ["member2"],
  );
  await click("已完成");
  assert.equal(await dialog.getByText("项目资料.zip").count(), 0);
  assert.equal(await dialog.locator(".traffic").count(), 0);
  await click("进行中 (2)");
  assert.equal(await dialog.getByText("项目资料.zip").count(), 0);
  await dialog.getByText("离线资料", { exact: true }).waitFor();
  await click("待处理 (1)");
  await group.check();
  await click("批量取消等待");
  await page.getByText("仅处理 小周").waitFor();
  await click("确认取消等待");
  await dialog.getByText("已处理 1 项", { exact: true }).waitFor();
  assert.deepEqual(
    await page.evaluate(() =>
      window.calls
        .filter((c) => c.cmd === "cancel_group_job")
        .map((c) => c.args),
    ),
    [{ uid: "member0", recipient: "member1" }],
  );
  await click("进行中 (2)");
  await click("取消待发");
  await click("确认移除");
  await dialog
    .getByText("离线资料", { exact: true })
    .waitFor({ state: "hidden" });
  await click("待处理 (1)");
  await group.check();
  await click("批量恢复中断任务");
  await page.getByText("仅处理 小赵").waitFor();
  await click("确认恢复中断任务");
  await dialog.getByText("已处理 1 项", { exact: true }).waitFor();
  assert.deepEqual(
    await page.evaluate(
      () => window.calls.find((c) => c.cmd === "retry_group_batch").args,
    ),
    { uid: "member0", recipients: ["member3"], interruptedOnly: true },
  );
  await group.check();
  await click("批量重试");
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

test("文件传输四类区分收发、托管中断和已送达图片，筛选同步更新计数", async (t) => {
  const { page, click, shot, listMenu } = await screen(t);
  await page.evaluate(() => {
    window.tasks = [
      ["等对方接收", "waiting"],
      ["来件", "waiting", { outgoing: false }],
      ["已托管", "cancelled", { interrupted: true, outbox_managed: true }],
      ["取消", "cancelled"],
      ["拒收", "rejected"],
      ["过期", "expired"],
      ["普通失败", "failed"],
      ["待恢复", "cancelled", { interrupted: true }],
      ["已完成", "completed"],
      ["回执", "waiting", { image_acknowledged: true }],
      ["已送达", "expired", { image_acknowledged: true }],
    ].map(([name, stage, extra], i) => ({
      id: 800 + i,
      key: "a",
      at: Date.now(),
      item: {
        uid: "status" + i,
        stage,
        outgoing: true,
        done: 0,
        file: {
          name: name + (extra?.image_acknowledged ? ".png" : ".txt"),
          image: !!extra?.image_acknowledged,
          size: 512,
        },
        ...extra,
      },
    }));
    window.outbox = ["waiting", "manual", "changed", "unknown", "expired"].map(
      (state, i) => ({
        key: "a",
        id: 901 + i,
        body: "排队" + i + ".zip",
        state,
        file: { size: 512, attempts: i === 0 ? 1 : 0 },
      }),
    );
  });
  await click("文件传输");
  const dialog = page.getByRole("dialog").first();
  const rows = dialog.locator(".task-list");
  const files = () =>
    rows.locator(".file-card strong, .pending-block [title]").allTextContents();
  await dialog.getByText("排队4.zip").waitFor();
  await dialog.getByText("来件.txt").waitFor();
  assert.equal((await files()).length, 16);
  assert.equal(
    await dialog.getByRole("checkbox", { name: "选择 已托管.txt" }).count(),
    0,
  );
  assert.equal(await dialog.locator(".traffic, progress").count(), 0);
  await click("进行中 (2)");
  assert.deepEqual(await files(), ["排队0.zip", "等对方接收.txt"]);
  await click("待处理 (6)");
  assert.deepEqual(await files(), [
    "排队1.zip",
    "排队2.zip",
    "排队3.zip",
    "待恢复.txt",
    "普通失败.txt",
    "来件.txt",
  ]);
  await dialog.getByLabel("选择 来件.txt").check();
  await click("批量拒绝");
  await page.getByRole("button", { name: "确认拒绝" }).waitFor();
  await click("上一步");
  assert.equal(
    await page.evaluate(
      () => window.calls.filter((c) => c.cmd === "cancel_file").length,
    ),
    0,
  );
  await click("已完成");
  assert.deepEqual(await files(), ["已送达.png", "回执.png", "已完成.txt"]);
  assert.equal(
    await rows.getByRole("button", { name: /取消|重新发送/ }).count(),
    0,
  );
  assert.equal(await dialog.locator(".bulk-tools").count(), 0);
  await dialog.getByRole("button", { name: "图片", exact: true }).click();
  await dialog.getByText("回执.png").waitFor();
  assert.deepEqual(await files(), ["已送达.png", "回执.png"]);
  await dialog.getByRole("searchbox").fill("回执");
  await dialog.getByText("回执.png").waitFor();
  assert.deepEqual(await files(), ["回执.png"]);
  await shot("filtered-transfer");
});

test("文件传输只对选中的任务生效，状态变化清除勾选，已暂停和排队隐藏速度", async (t) => {
  const { page, click, shot, listMenu } = await screen(t);
  await page.emulateMedia({ colorScheme: "dark" });
  await page.setViewportSize({ width: 760, height: 510 });
  await page.evaluate(() => {
    window.outbox = ["年度计划.pdf", "项目清单.xlsx", "效果图.png"].map(
      (body, i) => ({
        key: "a",
        id: 510 + i,
        body,
        state: "waiting",
        file: { size: 91236, attempts: 0 },
      }),
    );
    window.sample = {
      uid: "live",
      stage: "transferring",
      outgoing: true,
      done: 16384,
      bps: 4096,
      paused: true,
      file: { name: "会议纪要.pdf", image: false, size: 131072 },
    };
    window.mockTransfer({ id: 55, item: window.sample });
  });
  await click("文件传输");
  const dialog = page.getByRole("dialog").first();
  await dialog.getByText("效果图.png").waitFor();
  assert.equal(
    await dialog.locator(".bulk-tools,.traffic, progress").count(),
    0,
  );
  assert.equal(
    await dialog.getByRole("button", { name: /批量取消待发/ }).count(),
    0,
  );
  await dialog.getByLabel("选择待发 项目清单.xlsx").check();
  await click("批量取消待发（1）");
  const confirm = page.getByRole("dialog").last();
  await confirm.getByText(/项目清单.xlsx/).waitFor();
  assert.equal(await confirm.getByText(/年度计划.pdf|效果图.png/).count(), 0);
  await click("确认移除");
  await dialog.getByText("项目清单.xlsx").waitFor({ state: "hidden" });
  assert.deepEqual(
    await page.evaluate(() => window.outbox.map((i) => i.id)),
    [510, 512],
  );
  await click("进行中 (3)");
  await dialog.getByLabel("选择 会议纪要.pdf").check();
  await dialog.getByRole("button", { name: "批量继续" }).waitFor();
  await page.evaluate(() =>
    window.mockProgress({
      ...window.sample,
      stage: "completed",
      done: 131072,
      paused: false,
    }),
  );
  await dialog
    .getByRole("button", { name: "进行中 (2)", pressed: true })
    .waitFor();
  assert.equal(await dialog.locator(".bulk-tools").count(), 0);
  assert.equal(await dialog.getByText("会议纪要.pdf").count(), 0);
  await shot("waiting-dark");
  await click("已完成");
  await dialog.getByText("会议纪要.pdf").waitFor();
  assert.equal(await dialog.locator(".traffic, progress").count(), 0);
});

test("内网通图片接收失败后可在原卡片重新接收，旧记录和群文件没有此操作", async (t) => {
  const { page } = await screen(t);
  const card = (name) => page.locator(".file-card").filter({ hasText: name });
  const again = (name) => card(name).getByRole("button", { name: "重新接收" });
  await page.evaluate(() => {
    window.failedImage = {
      uid: "image461",
      file: { name: "图片-301.png", size: 0, image: true },
      outgoing: false,
      stage: "failed",
      done: 0,
      detail: "连接已中断",
      native_image: {
        device: "a".repeat(32),
        fid: "301",
        digest: "0".repeat(32),
      },
    };
    const failed = window.failedImage;
    window.mockTransfer({ id: 461, item: failed });
    // Rows written before this version have no stored digest.
    window.mockTransfer({
      id: 462,
      item: {
        ...failed,
        uid: "old-row",
        native_image: undefined,
        file: { ...failed.file, name: "旧图.png" },
        detail: "连接已中断，请让对方重新发送",
      },
    });
    window.mockTransfer({
      id: 463,
      item: {
        ...failed,
        uid: "share-row",
        file: { ...failed.file, name: "群图.png" },
        group_share: {
          durable: false,
          auto_until: 0,
          repeated: false,
          room: "r",
          member: "a".repeat(32),
          ticket: "t",
          post: "p",
        },
      },
    });
  });
  await again("图片-301.png").waitFor();
  await card("图片-301.png").getByText("连接已中断", { exact: true }).waitFor();
  assert.equal(await again("旧图.png").count(), 0);
  await card("旧图.png").getByText("连接已中断，请让对方重新发送").waitFor();
  assert.equal(await again("群图.png").count(), 0);
  await page.evaluate(() => window.peerOffline());
  assert.ok(await again("图片-301.png").isDisabled());
  await page.evaluate(() => window.peerOnline());
  await again("图片-301.png").click();
  await card("图片-301.png").getByText("接收中", { exact: true }).waitFor();
  assert.equal(await again("图片-301.png").count(), 0);
  assert.deepEqual(
    await page.evaluate(() =>
      window.calls
        .filter((c) => c.cmd === "receive_again")
        .map((c) => c.args.uid),
    ),
    ["image461"],
  );
  await page.evaluate(() =>
    window.mockProgress({
      ...window.failedImage,
      file: { ...window.failedImage.file, size: 80 },
      stage: "completed",
      done: 80,
      detail: null,
      path: "D:/Files/图片-301.png",
    }),
  );
  // The same card now shows the saved picture.
  await page
    .locator('.file-card[data-stage="completed"][data-photo="true"]')
    .filter({ hasText: "图片-301.png" })
    .waitFor();
  assert.equal(await card("图片-301.png").getByText("连接已中断").count(), 0);
  assert.equal(await page.locator(".file-card").count(), 4);
});

test("内网通对方允许时，待接收的发出文件可主动发送", async (t) => {
  const { page } = await screen(t);
  const card = (name) => page.locator(".file-card").filter({ hasText: name });
  const push = (name) => card(name).getByRole("button", { name: "主动发送" });
  await page.evaluate(() => {
    const waiting = {
      uid: "push471",
      file: { name: "方案.docx", size: 2048, image: false },
      outgoing: true,
      stage: "waiting",
      done: 0,
      detail: null,
    };
    window.mockTransfer({ id: 471, item: waiting });
    window.mockTransfer({
      id: 472,
      item: {
        ...waiting,
        uid: "push472",
        file: { name: "截图.png", size: 2048, image: true },
      },
    });
    window.mockTransfer({
      id: 473,
      item: {
        ...waiting,
        uid: "push473",
        outgoing: false,
        file: { ...waiting.file, name: "收到.docx" },
      },
    });
  });
  await card("方案.docx").getByText("等待对方接收").waitFor();
  assert.equal(await push("方案.docx").count(), 0);
  await page.evaluate(() => window.allowPush(true));
  await push("方案.docx").waitFor();
  // Pictures go inline; incoming cards are answered with 接收.
  assert.equal(await push("截图.png").count(), 0);
  assert.equal(await push("收到.docx").count(), 0);
  await page.evaluate(() => window.peerOffline());
  await push("方案.docx").waitFor({ state: "hidden" });
  await page.evaluate(() => window.allowPush(true));
  await push("方案.docx").click();
  await card("方案.docx").getByText("已主动发送").waitFor();
  assert.equal(await push("方案.docx").count(), 0);
  assert.deepEqual(
    await page.evaluate(() =>
      window.calls.filter((c) => c.cmd === "push_file").map((c) => c.args.uid),
    ),
    ["push471"],
  );
});

test("允许对方主动发送在桌面与文件中保存，不改动传输限速", async (t) => {
  const { page, click } = await screen(t);
  await page.evaluate(() => {
    window.limits = {
      parallel: 4,
      uploadKib: 0,
      downloadKib: 256,
      activeSend: false,
    };
  });
  await click("设置");
  const dialog = page.getByRole("dialog");
  await click("桌面与文件");
  const toggle = dialog.getByRole("switch", { name: "允许对方主动发送" });
  await toggle.waitFor();
  assert.equal(await toggle.getAttribute("aria-checked"), "false");
  await toggle.click();
  await page.waitForFunction(() => window.limits?.activeSend === true);
  assert.deepEqual(await page.evaluate(() => window.limits), {
    parallel: 4,
    uploadKib: 0,
    downloadKib: 256,
    activeSend: true,
  });
  assert.equal(await toggle.getAttribute("aria-checked"), "true");
});
