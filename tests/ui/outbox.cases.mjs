import test from "node:test";
import assert from "node:assert/strict";
import { screen } from "../support/screen.mjs";

async function offlineComposer(page) {
  await page
    .locator(".peer-security")
    .getByText(/^离线 · /)
    .waitFor();
  await page.getByLabel("输入消息").waitFor();
  assert.equal(await page.getByText(/上线后自动发送|待发设置/).count(), 0);
}

test("签名单聊切到离线保留完整引用正文，超限时阻止提交并保留草稿", async (t) => {
  const { page, edit, menu, entry, click, listMenu } = await screen(t);
  const send = page.getByRole("button", { name: "发送", exact: true });
  const full = "字".repeat(4095) + "🍎";
  await edit.fill(full + "末");
  await page.getByText(/每段文字最多 4096/).waitFor();
  assert.ok(await send.isDisabled());
  await edit.fill(full);
  await page.evaluate(() => window.mcpMessage(480, "源".repeat(130), false));
  await menu(480);
  await entry("引用");
  await page
    .locator(".reply-draft")
    .getByText(/源{120}/)
    .waitFor();
  assert.ok(await send.isEnabled());
  await page.evaluate(() => window.peerOffline());
  await offlineComposer(page);
  assert.ok(await send.isEnabled());
  await edit.fill(full + "末");
  await page.getByText(/离线文字最多 4096/).waitFor();
  assert.ok(await send.isDisabled());
  await edit.press("Enter");
  assert.equal(await edit.innerText(), full + "末");
  await edit.fill(full);
  await click("发送");
  await page.locator(".queued-line").waitFor();
  assert.deepEqual(
    await page.evaluate(() =>
      window.calls
        .filter((c) => c.cmd === "enqueue_composition")
        .map(({ args: { draft } }) => [
          draft.reply,
          Array.from(draft.parts[0].text).length,
        ]),
    ),
    [[480, 4096]],
  );
  await click("编辑待发消息");
  const save = page.getByRole("button", { name: "保存修改" });
  assert.ok(await save.isEnabled());
  await page.getByLabel("编辑待发文字").fill(full + "末");
  assert.ok(await save.isDisabled());
});

test("内网通原生回复仅扣一次格式和摘要字数，两处编辑器能处理当前页外的引用", async (t) => {
  const { page, edit, menu, entry, click, listMenu } = await screen(t);
  await page.evaluate(() => window.presence("media"));
  await page.getByLabel("联系人列表").getByText("李川").click();
  await page.getByRole("button", { name: "发消息", exact: true }).click();
  await page.evaluate(() => window.receiveNative("🍎".repeat(130)));
  await menu(90);
  await entry("引用");
  const full = "字".repeat(3972) + "🍎";
  const send = page.getByRole("button", { name: "发送", exact: true });
  await edit.fill(full + "末");
  await page.getByText(/原生文字最多 4096.*3973/).waitFor();
  assert.ok(await send.isDisabled());
  await page.evaluate(() => window.peerOffline("192.0.2.13:2425"));
  await offlineComposer(page);
  await page.getByText(/离线文字最多 4096.*3973/).waitFor();
  assert.ok(await send.isDisabled());
  await edit.fill(full);
  await click("发送");
  await page.locator(".queued-line").waitFor();
  await page.evaluate(() => {
    const [queued] = window.outbox;
    window.outbox = [{ ...queued, reply: 899, body_limit: 3973 }];
    window.queueChanged(queued.key);
  });
  await page.locator(".queued-line").getByText("引用消息").waitFor();
  await click("编辑待发消息");
  const save = page.getByRole("button", { name: "保存修改" });
  assert.ok(await save.isEnabled());
  await page.getByLabel("编辑待发文字").fill(full + "末");
  assert.ok(await save.isDisabled());
  await click("取消编辑");
  await click("会话设置");
  await entry("待发送消息");
  await click("编辑待发送");
  await page.getByLabel("待发送文字").fill(full + "末");
  assert.ok(await save.isDisabled());
  await page.getByLabel("待发送文字").fill(full);
  assert.ok(await save.isEnabled());
});

test("过期记录可核对且不占用离线附件和会话待发名额", async (t) => {
  const { page, click, entry, listMenu } = await screen(t);
  await page.evaluate(() => {
    window.peerOffline();
    window.outbox = Array.from({ length: 32 }, (_, n) => ({
      key: "a",
      id: n + 1,
      body: "原记录" + n,
      state: n % 2 ? "expired" : "waiting",
      expires: 1,
    }));
    window.queueChanged();
  });
  await offlineComposer(page);
  await page.locator(".queued-line").getByText("已过期").nth(31).waitFor();
  await click("选择文件");
  await click("发送");
  await click("确认发送");
  await page.locator(".queued-line").getByText("排期.xlsx").waitFor();
  await click("会话设置");
  await entry("待发送消息");
  await page.getByText("1 / 32", { exact: true }).waitFor();
  assert.equal(
    await page.getByLabel("待发送列表").getByRole("listitem").count(),
    33,
  );
});

test("离线单聊直接回车入队，防连发，切换与重载后仍能取消", async (t) => {
  const { page, click, edit, open, listMenu } = await screen(t);
  await page.evaluate(() => {
    window.pauseQueue = true;
    window.peerOffline();
  });
  await offlineComposer(page);
  await edit.fill("等你回办公室再看");
  await edit.press("Enter");
  await page.waitForFunction(() => !!window.releaseQueue);
  await page.keyboard.press("Enter");
  await page.evaluate(() => {
    window.pauseQueue = false;
    window.releaseQueue();
  });
  const queued = page.locator(".queued-line");
  await queued.getByText("等待上线").waitFor();
  assert.equal(await queued.count(), 1);
  assert.equal((await edit.innerText()).trim(), "");
  assert.equal(await page.getByRole("dialog").count(), 0);
  assert.equal(await queued.getByText(/已送达|已发送/).count(), 0);
  await edit.fill("还有一条");
  await click("发送");
  await queued.getByText("还有一条").waitFor();
  const commands = await page.evaluate(() =>
    window.calls.filter((c) =>
      ["send_message", "enqueue_text", "submit_queued"].includes(c.cmd),
    ),
  );
  assert.deepEqual(
    commands.map((c) => c.cmd),
    ["enqueue_text", "enqueue_text"],
  );
  assert.deepEqual(commands[0].args.schedule, {
    id: null,
    manual: false,
    ttl: 0,
  });
  assert.equal(commands[0].args.key, "a");
  await queued.last().getByRole("button", { name: "取消待发消息" }).click();
  await queued.getByText("还有一条").waitFor({ state: "detached" });
  await click("会话");
  await page.getByText("陈松", { exact: true }).first().click();
  await queued.waitFor({ state: "detached" });
  await page.getByText("林清", { exact: true }).first().click();
  await queued.getByText("等你回办公室再看").waitFor();
  await page.evaluate(() =>
    sessionStorage.setItem("mock-outbox", JSON.stringify(window.outbox)),
  );
  await page.reload({ waitUntil: "networkidle" });
  await page.evaluate(() => {
    window.outbox = JSON.parse(sessionStorage.getItem("mock-outbox"));
  });
  await open();
  await page.evaluate(() => window.peerOffline());
  await queued.getByText("等待上线").waitFor();
  await click("取消待发消息");
  await queued.waitFor({ state: "detached" });
  assert.deepEqual(await page.evaluate(() => window.outbox), []);
});

test("离线内网通用原生身份排队，入队失败保留草稿，送出事件清除待发", async (t) => {
  const { page, click, edit, listMenu } = await screen(t);
  await page.evaluate(() => window.presence("ready"));
  await page.getByLabel("联系人列表").getByText("李川").click();
  await page.getByRole("button", { name: "发消息", exact: true }).click();
  await page.evaluate(() => {
    window.failQueue = "待发送队列已满";
    window.presence("gone");
  });
  await offlineComposer(page);
  await edit.fill("明天见 👋");
  await click("发送");
  await page.getByText(/待发送队列已满/).waitFor();
  assert.equal((await edit.innerText()).trim(), "明天见 👋");
  assert.equal(await page.locator(".queued-line").count(), 0);
  await page.evaluate(() => (window.failQueue = ""));
  await click("发送");
  const queued = page.locator(".queued-line");
  await queued.getByText("明天见 👋").waitFor();
  assert.equal(
    await page.evaluate(
      () =>
        window.calls.find((c) => c.cmd === "enqueue_text").args.peer.nwt_uid,
    ),
    "a".repeat(32),
  );
  await page.evaluate(() => {
    window.outbox = [];
    window.queueChanged("new-contact");
  });
  await queued.waitFor({ state: "detached" });
});

test("离线引用随回复一起入队，无可信身份的联系人不能排队", async (t) => {
  const { page, edit, menu, entry, click, listMenu } = await screen(t);
  await edit.fill("保留引用");
  await menu(4);
  await entry("引用");
  await page.evaluate(() => window.peerOffline());
  await offlineComposer(page);
  await page.locator(".reply-draft").waitFor();
  await edit.press("Enter");
  await page.locator(".queued-line").getByText("保留引用").waitFor();
  const queued = await page.evaluate(() =>
    window.calls.filter((c) =>
      ["enqueue_text", "enqueue_composition", "reply_message"].includes(c.cmd),
    ),
  );
  assert.equal(queued.length, 1);
  assert.equal(queued[0].cmd, "enqueue_composition");
  assert.equal(queued[0].args.draft.reply, 4);
  assert.deepEqual(queued[0].args.draft.parts, [
    { kind: "text", text: "保留引用", mentions: [] },
  ]);
  assert.equal(await page.locator(".reply-draft").count(), 0);
  await page.getByText("陈松", { exact: true }).first().click();
  await page.getByRole("button", { name: "发消息", exact: true }).click();
  await page.evaluate(() => window.peerOffline("b"));
  await page.locator(".offline-panel").waitFor();
  assert.equal(await edit.count(), 0);
  assert.equal(
    await page.getByRole("button", { name: "选择文件", exact: true }).count(),
    0,
  );
});

test("本机回声离线可直接发送文字和引用，MCP 待发只能取消", async (t) => {
  const { page, edit, click, menu, entry, listMenu } = await screen(t);
  await page.evaluate(() => window.echoOnline());
  await page.getByLabel("联系人列表").getByText("回声助手").click();
  await page.getByRole("button", { name: "发消息", exact: true }).click();
  await page.evaluate(() => window.peerOffline("local:echo"));
  await offlineComposer(page);
  assert.equal(
    await page.getByRole("button", { name: /^选择文件夹?$/ }).count(),
    0,
  );
  await edit.fill("本机测试");
  await click("发送");
  const queued = page.locator(".queued-line");
  await queued.getByText("等待上线").waitFor();
  assert.equal(await page.evaluate(() => window.outbox[0].key), "local:echo");
  await click("取消待发消息");
  await queued.waitFor({ state: "detached" });
  await page.evaluate(() => window.echoMessage());
  await menu(34);
  await entry("引用");
  await edit.fill("回声回复");
  await edit.press("Enter");
  await queued.getByText("回声回复").waitFor();
  assert.equal(await page.evaluate(() => window.outbox[0].reply), 34);
  await click("取消待发消息");
  await queued.waitFor({ state: "detached" });
  await page.evaluate(() => {
    window.outbox = [
      {
        key: "local:echo",
        id: 7,
        body: "来自客户端",
        state: "waiting",
        mcp: true,
      },
    ];
    window.echoOnline();
    window.queueChanged("local:echo");
  });
  await queued.getByText("来自 MCP · 本次运行有效").waitFor();
  await click("会话设置");
  await page.getByRole("menuitem", { name: "待发送消息" }).click();
  await page
    .getByLabel("待发送列表")
    .getByText("来自 MCP · 本次运行有效")
    .waitFor();
  for (const name of ["编辑待发送", "立即发送", "添加文件"]) {
    assert.equal(
      await page.getByRole("button", { name, exact: true }).count(),
      0,
    );
  }
  await click("取消待发送");
  await page.getByText("暂无待发送消息").waitFor();
});

test("只有名片但身份无效时，既不能直发也不能排队", async (t) => {
  const { page, edit, listMenu } = await screen(t);
  await page.evaluate(() => window.presence("native", undefined, "invalid"));
  await page.getByLabel("联系人列表").getByText("李川").click();
  await page.getByRole("button", { name: "发消息", exact: true }).click();
  await page.getByText(/暂未建立原生文字连接/).waitFor();
  assert.equal(await edit.count(), 0);
  await page.evaluate(() => window.peerOffline("192.0.2.13:2425"));
  await page.locator(".peer-security").getByText(/^离线/).waitFor();
  assert.equal(await edit.count(), 0);
  assert.equal(
    await page.getByRole("button", { name: "选择文件", exact: true }).count(),
    0,
  );
});

test("离线单聊待发列表仅管理已排队的内容，编辑保留自动发送", async (t) => {
  const { page, click, shot, edit, listMenu } = await screen(t);
  await page.evaluate(() => window.presence("ready"));
  await page.getByLabel("联系人列表").getByText("李川").click();
  await page.getByRole("button", { name: "发消息", exact: true }).click();
  await page.evaluate(() => window.presence("gone"));
  await offlineComposer(page);
  await edit.fill("到办公室后请看下周排期");
  await click("发送");
  await page.locator(".queued-line").getByText("等待上线").waitFor();
  await click("会话设置");
  await page.getByRole("menuitem", { name: "待发送消息" }).click();
  const dialog = page.getByRole("dialog");
  await dialog.getByText("等待上线", { exact: true }).waitFor();
  assert.equal(await dialog.locator("textarea,select").count(), 0);
  assert.equal(
    await dialog.getByRole("button", { name: /加入待发送|添加文件/ }).count(),
    0,
  );
  await click("编辑待发送");
  await dialog.getByLabel("待发送文字").fill("上午请看下周排期");
  await click("保存修改");
  await dialog.getByText("上午请看下周排期", { exact: true }).waitFor();
  assert.equal(await page.evaluate(() => window.outbox[0].state), "waiting");
  await shot("outbox");
  await click("取消待发送");
  await page.getByText("暂无待发送消息").waitFor();
  assert.equal(
    await page.evaluate(
      () => window.calls.filter((c) => c.cmd === "send_message").length,
    ),
    0,
  );
});

test("旧手动待发送文字保留有效期，可修改、手动提交和批量取消", async (t) => {
  const { page, click, shot, listMenu } = await screen(t);
  const expires = Math.floor(Date.now() / 1000) + 3600;
  await page.evaluate((expires) => {
    window.outbox = [
      {
        key: "192.0.2.13:2425",
        id: 1,
        body: "第一版",
        state: "manual",
        expires,
      },
    ];
    window.presence("media");
  }, expires);
  await page.getByLabel("联系人列表").getByText("李川").click();
  await page.getByRole("button", { name: "发消息", exact: true }).click();
  await click("会话设置");
  await page.getByRole("menuitem", { name: "待发送消息" }).click();
  await click("编辑待发送");
  await page.getByLabel("待发送文字").fill("更新后的排期");
  await click("保存修改");
  await page.getByLabel("待发送列表").getByText("更新后的排期").waitFor();
  const [item] = await page.evaluate(() => window.outbox);
  assert.equal(item.state, "manual");
  assert.equal(item.expires, expires);
  await page.getByText(/到期/).first().waitFor();
  await shot("scheduled");
  await click("立即发送");
  await page.getByText("暂无待发送消息").waitFor();
  await page.evaluate(() => {
    const key = "192.0.2.13:2425";
    window.outbox = [
      { key, id: 2, body: "一", state: "manual" },
      { key, id: 3, body: "二", state: "waiting" },
    ];
    window.queueChanged(key);
  });
  await page.getByRole("button", { name: /批量取消待发送/ }).click();
  await click("确认取消");
  await page.getByText("暂无待发送消息").waitFor();
});

test("会话列表保留失去联系人的旧任务，只能查看和取消该会话", async (t) => {
  const { page, click, listMenu } = await screen(t);
  await page.evaluate(() => {
    window.outbox = [
      { key: "orphan", id: 1, body: "旧会话草案", state: "manual" },
      { key: "a", id: 2, body: "林清的消息", state: "waiting" },
    ];
  });
  await click("会话");
  const recent = page.getByLabel("最近会话");
  await recent.getByText("[待发送]").waitFor();
  // Listed after the real conversations, but not under 只看未读.
  const missing = recent.getByText("原联系人不可用");
  await listMenu();
  await click("只看未读");
  assert.equal(await missing.count(), 0);
  await listMenu();
  await click("全部会话");
  await missing.click();
  const dialog = page.getByRole("dialog");
  await dialog.getByText("旧会话草案").waitFor();
  assert.equal(await dialog.getByText("林清的消息").count(), 0);
  assert.equal(
    await dialog.getByRole("button", { name: /编辑待发送|立即发送/ }).count(),
    0,
  );
  await click("取消待发送");
  await dialog.getByText("暂无待发送消息").waitFor();
  assert.deepEqual(
    await page.evaluate(
      () => window.calls.find((c) => c.cmd === "cancel_queued").args,
    ),
    { key: "orphan", id: 1 },
  );
  await page.keyboard.press("Escape");
  await missing.waitFor({ state: "detached" });
  await recent.getByText("林清", { exact: true }).waitFor();
  assert.deepEqual(await page.evaluate(() => window.outbox.map((i) => i.key)), [
    "a",
  ]);
});

test("离线文字和附件在同一输入框按顺序确认，按令牌排队并在原会话中取消", async (t) => {
  const { page, click, shot, edit, listMenu } = await screen(t);
  await page.evaluate(() => window.presence("ready"));
  await page.getByLabel("联系人列表").getByText("李川").click();
  await page.getByRole("button", { name: "发消息", exact: true }).click();
  await page.evaluate(() => window.presence("gone"));
  await offlineComposer(page);
  await edit.fill("请查看附件");
  await edit.press("End");
  await click("选择文件");
  await edit.getByText("排期.xlsx").waitFor();
  await click("选择文件夹");
  await edit.getByText("设计资料").waitFor();
  const dialog = page.getByRole("dialog");
  assert.equal(await dialog.count(), 0);
  await click("发送");
  await dialog.getByText("排期.xlsx").waitFor();
  await dialog.getByText("设计资料").waitFor();
  await dialog.getByText("请查看附件").waitFor();
  await dialog.getByText(/24 小时/).waitFor();
  assert.equal(await dialog.locator("textarea,select").count(), 0);
  assert.equal(
    await page.evaluate(() =>
      window.calls.some((c) =>
        [
          "pick_pending",
          "enqueue_files",
          "enqueue_composition",
          "enqueue_text",
        ].includes(c.cmd),
      ),
    ),
    false,
  );
  await shot("pending-preview");
  await click("确认发送");
  const rows = page.locator(".queued-line");
  await rows.getByText("排期.xlsx").waitFor();
  await rows.getByText("设计资料").waitFor();
  assert.equal(await rows.getByText("等待上线").count(), 3);
  const calls = await page.evaluate(() =>
    window.calls.filter((c) => c.cmd === "enqueue_composition"),
  );
  assert.equal(calls.length, 1);
  const { draft } = calls[0].args;
  assert.deepEqual(draft.parts, [
    { kind: "text", text: "请查看附件", mentions: [] },
    { kind: "file", token: "picked", picture: false },
    { kind: "file", token: "folder-token", picture: false },
  ]);
  assert.equal(draft.key, "new-contact");
  assert.equal(draft.peer.nwt_uid, "a".repeat(32));
  assert.equal((await edit.innerText()).trim(), "");
  assert.equal(await page.getByRole("button", { name: "立即发送" }).count(), 0);
  await rows.getByText("请查看附件").waitFor();
  await click("文件传输");
  await dialog.getByText("设计资料", { exact: true }).waitFor();
  assert.equal(
    await dialog.getByRole("button", { name: "待发送中心" }).count(),
    0,
  );
  assert.equal(await dialog.getByText("请查看附件").count(), 0);
  await page.keyboard.press("Escape");
  await dialog.waitFor({ state: "hidden" });
  await click("会话设置");
  await page.getByRole("menuitem", { name: "待发送消息" }).click();
  const list = page.getByLabel("待发送列表");
  await list.getByText("设计资料").waitFor();
  assert.equal(await dialog.getByLabel("搜索待发送").count(), 0);
  assert.equal(await list.locator("li").count(), 3);
  const file = list.getByRole("listitem").filter({ hasText: "排期.xlsx" });
  await file.getByRole("button", { name: "取消待发送" }).click();
  await file.waitFor({ state: "detached" });
  assert.equal(await list.locator("li").count(), 2);
  await page.setViewportSize({ width: 390, height: 660 });
  await shot("outbox-narrow");
  assert(
    await page
      .locator(".outbox-dialog")
      .evaluate((e) => e.scrollWidth <= e.clientWidth + 1),
  );
  assert.equal(
    await page.evaluate(() =>
      window.calls.some((c) =>
        ["send_message", "send_composition", "submit_queued"].includes(c.cmd),
      ),
    ),
    false,
  );
});

test("离线附件可取消选择、排队失败后重试、直接从聊天取消，身份变化后不提交", async (t) => {
  const { page, click, listMenu } = await screen(t);
  await page.evaluate(() => window.peerOffline());
  await offlineComposer(page);
  await click("选择文件");
  await click("发送");
  await click("返回编辑");
  await page.getByRole("dialog").waitFor({ state: "hidden" });
  await click("移除 排期.xlsx");
  assert.equal(
    await page.evaluate(() =>
      window.calls.some((c) =>
        ["enqueue_files", "enqueue_composition"].includes(c.cmd),
      ),
    ),
    false,
  );
  await page.evaluate(() => {
    window.failQueue = "文件校验失败";
  });
  await click("选择文件夹");
  await click("发送");
  await click("确认发送");
  await page
    .getByRole("dialog")
    .getByText(/文件校验失败/)
    .waitFor();
  assert.equal(await page.locator(".queued-line").count(), 0);
  await page.evaluate(() => {
    window.failQueue = "";
  });
  await click("确认发送");
  await page.locator(".queued-line").getByText("设计资料").waitFor();
  await click("取消待发附件");
  await page.locator(".queued-line").waitFor({ state: "detached" });
  assert.deepEqual(await page.evaluate(() => window.outbox), []);
  await click("选择文件");
  await click("发送");
  await page.getByRole("dialog").getByText("排期.xlsx").waitFor();
  await page.evaluate(() => window.replaceDevice());
  await page.getByRole("dialog").waitFor({ state: "hidden" });
  await page.getByText(/设备身份有变/).waitFor();
  assert.equal(
    await page.evaluate(
      () => window.calls.filter((c) => c.cmd === "enqueue_composition").length,
    ),
    2,
  );
});

test("旧手动待发附件按文件通道显示等待原因和立即发送", async (t) => {
  const { page, click, shot, listMenu } = await screen(t);
  await page.evaluate(() => {
    window.outbox = [
      {
        key: "192.0.2.13:2425",
        id: 1,
        body: "下周排期.xlsx",
        state: "manual",
        file: { size: 8192, items: null, attempts: 0 },
      },
    ];
    window.presence("chat");
  });
  await page.getByLabel("联系人列表").getByText("李川").click();
  await page.getByRole("button", { name: "发消息", exact: true }).click();
  await click("会话设置");
  await page.getByRole("menuitem", { name: "待发送消息" }).click();
  await page
    .getByLabel("待发送列表")
    .getByText(/等待文件通道/)
    .waitFor();
  await page.evaluate(() => window.presence("media"));
  await page.getByRole("button", { name: "立即发送" }).waitFor();
  await shot("outbox-online");
  await page.keyboard.press("Escape");
  await page.getByText("1 项待手动发送").waitFor();
  await click("查看待发送");
  await click("立即发送");
  await page.getByText("暂无待发送消息").waitFor();
  assert.equal(
    await page.evaluate(
      () => window.calls.filter((c) => c.cmd === "submit_queued").length,
    ),
    1,
  );
});
