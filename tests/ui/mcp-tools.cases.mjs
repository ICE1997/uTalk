import test from "node:test";
import assert from "node:assert/strict";
import { screen } from "../support/screen.mjs";
import policy from "../fixtures/mcp-tools.json" with { type: "json" };

test("MCP 授权页工具、默认禁用项与桌面和桥接程序一致", async (t) => {
  const { page } = await screen(t);
  const actual = await page.evaluate(async () => {
    const { toolNames, allowedTools } =
      await import("/src/features/mcp/McpTools.tsx");
    return {
      names: Object.keys(toolNames),
      defaults: allowedTools(null),
      empty: allowedTools([]),
    };
  });
  const expected = [
    ...policy.read,
    ...policy.sendHistory,
    ...policy.send,
    ...policy.localAction,
  ].sort();
  assert.deepEqual(actual.names.sort(), expected);
  assert.deepEqual(
    actual.defaults.sort(),
    expected.filter((t) => !policy.disabledByDefault.includes(t)),
  );
  assert.deepEqual(actual.empty, []);
});

test("MCP 关闭或直接发送时无审批入口和浮层，输入中的消息保持焦点", async (t) => {
  const { page, edit, click } = await screen(t);
  const modal = page.getByRole("dialog");
  const assertSilent = async () => {
    assert.equal(
      await page.locator(".draft-toast,.approvals-dialog").count(),
      0,
    );
    assert.equal(
      await page.getByRole("button", { name: /AI 草稿审批/ }).count(),
      0,
    );
    assert.equal(await modal.count(), 0);
    assert.deepEqual(
      await page.evaluate(() =>
        window.calls
          .filter(
            ({ cmd, args }) =>
              /^mcp_(drafts|approve|reject|preview)/.test(cmd) ||
              ["mcp-drafts", "mcp-open-drafts"].includes(args.event),
          )
          .map(({ cmd }) => cmd),
      ),
      [],
    );
  };
  await page.evaluate(() => window.dispatchEvent(new Event("focus")));
  await assertSilent();
  await click("设置");
  await click("AI 与 MCP");
  await modal.getByText(/新客户端默认只读/).waitFor();
  assert.doesNotMatch(await modal.innerText(), /审批|待审/);
  await modal.getByRole("switch", { name: "本机 MCP 服务" }).click();
  await click("新增客户端");
  await click("自定义");
  await modal.getByLabel("客户端名称").fill("消息助手");
  await modal.getByRole("checkbox", { name: /林清/ }).check();
  const send = modal.getByRole("switch", { name: "允许直接发送单聊消息" });
  await send.click();
  await modal.getByText(/无需确认/).waitFor();
  await click("授权并生成配置");
  await click("暂不复制");
  await modal.locator('.mcp-client-info small[title*="单聊直发"]').waitFor();
  await page.keyboard.press("Escape");
  await modal.waitFor({ state: "detached" });
  await page.setViewportSize({ width: 390, height: 680 });
  await edit.fill("正在编辑的内容");
  await page.evaluate(() => {
    window.mcpMessage(88, "由消息助手发出");
    window.mcp.logs.push({
      name: "消息助手",
      tool: "send_message",
      at: Date.now(),
      count: 1,
      ok: true,
    });
    window.dispatchEvent(new Event("focus"));
  });
  await page
    .locator('.line[data-id="88"]')
    .getByText("由消息助手发出")
    .waitFor();
  assert.equal(await edit.textContent(), "正在编辑的内容");
  assert.ok(await edit.evaluate((el) => el.contains(document.activeElement)));
  await assertSilent();
  assert.equal(
    await page.evaluate(() => window.calls.some((c) => c.cmd === "mcp_sends")),
    false,
  );
  await click("返回主页");
  await click("设置");
  await click("AI 与 MCP");
  await click("调用记录");
  await modal.getByText(/消息助手 · 发送单聊消息/).waitFor();
  await modal.getByText("调用成功", { exact: true }).waitFor();
  assert.equal(
    await page.evaluate(() => window.calls.some((c) => c.cmd === "mcp_sends")),
    true,
  );
});

test("MCP 群聊和成员权限独立，附件需选目录，关闭发送权限时释放授权目录", async (t) => {
  const { page, click, shot } = await screen(t);
  const modal = page.getByRole("dialog");
  await page.evaluate(() => {
    window.mcp.enabled = true;
    window.groupTransfer();
  });
  await page.setViewportSize({ width: 390, height: 844 });
  await click("返回主页");
  await click("设置");
  await click("AI 与 MCP");
  await click("新增客户端");
  await click("自定义");
  await modal.getByLabel("客户端名称").fill("绘图助理");
  const toggle = (name) => modal.getByRole("switch", { name });
  const group = toggle("允许直接发送群聊消息");
  const members = toggle("允许读取群成员");
  const attachment = toggle("允许直接发送附件");
  const submit = modal.getByRole("button", { name: "授权并生成配置" });
  for (const item of [group, members, attachment])
    assert.equal(await item.getAttribute("aria-checked"), "false");
  assert.ok(await attachment.isDisabled());
  await members.click();
  await modal.getByText(/群聊权限需至少选择一个群聊/).waitFor();
  await modal.getByRole("checkbox", { name: /绘图小组/ }).check();
  assert.ok(await submit.isEnabled());
  await group.click();
  await attachment.click();
  assert.ok(await submit.isDisabled());
  const add = modal.getByRole("button", { name: "添加目录" });
  await add.click();
  assert.ok(await submit.isDisabled());
  const root = "D:\\部门\\交付材料\\" + "设计资料".repeat(9);
  await page.evaluate((path) => {
    window.nextRoot = path;
  }, root);
  await add.click();
  await modal.getByText(root).waitFor();
  assert.ok(await submit.isEnabled());
  await add.click();
  await modal.getByText(/该目录已添加/).waitFor();
  assert.equal(await modal.locator(".mcp-root").count(), 1);
  await modal.getByText(/直接发送消息和附件/).waitFor();
  await shot("mcp-grant-group");
  assert.ok(await modal.evaluate((el) => el.scrollWidth <= el.clientWidth + 1));
  await modal.getByRole("button", { name: /移除目录/ }).click();
  assert.ok(await submit.isDisabled());
  for (let i = 1; i <= 8; i++) {
    await page.evaluate((i) => {
      window.nextRoot = "D:\\共享资料" + i;
    }, i);
    await add.click();
    await modal.getByText("D:\\共享资料" + i).waitFor();
  }
  assert.ok(await add.isDisabled());
  await submit.click();
  await click("暂不复制");
  const client = await page.evaluate(() => window.mcp.clients[0]);
  assert.equal(client.can_group, true);
  assert.equal(client.can_members, true);
  assert.equal(client.can_attach, true);
  assert.equal(client.can_draft, false);
  assert.equal(client.roots.length, 8);
  await click("编辑授权");
  assert.equal(await modal.locator(".mcp-root").count(), 8);
  await group.click();
  assert.equal(await attachment.getAttribute("aria-checked"), "false");
  assert.equal(await modal.locator(".mcp-root").count(), 0);
  await click("保存授权");
  await modal.getByText("授权已更新").waitFor();
  const changed = await page.evaluate(() => window.mcp.clients[0]);
  assert.equal(changed.can_group, false);
  assert.equal(changed.can_members, true);
  assert.equal(changed.can_attach, false);
  assert.deepEqual(changed.roots, []);
});

test("MCP 直发同时受会话、权限开关和工具白名单约束，记录区分发送与查询", async (t) => {
  const { page, click, shot } = await screen(t);
  await page.evaluate(() => {
    window.mcp.enabled = true;
    window.groupTransfer();
  });
  const modal = page.getByRole("dialog");
  await click("设置");
  await click("AI 与 MCP");
  await click("新增客户端");
  await click("自定义");
  await modal.getByLabel("客户端名称").fill("发送助手");
  await modal.getByRole("checkbox", { name: /林清/ }).check();
  const group = modal.getByRole("switch", { name: "允许直接发送群聊消息" });
  await group.click();
  await modal.getByText(/群聊权限需至少选择一个群聊/).waitFor();
  const grant = modal.getByRole("button", { name: "授权并生成配置" });
  assert.ok(await grant.isDisabled());
  await modal.getByRole("checkbox", { name: /绘图小组/ }).check();
  const tools = modal.locator(".mcp-tools");
  await tools.locator("summary").click();
  const tool = (key) => tools.getByRole("checkbox", { name: new RegExp(key) });
  const summary = modal.locator(".mcp-grant-summary");
  await click("清空选择");
  await tool("send_message").check();
  assert.equal(await summary.count(), 0);
  await tool("send_reply").check();
  await summary.getByText("群聊直发").waitFor();
  await tool("send_reply").uncheck();
  assert.equal(await summary.count(), 0);
  await tool("send_group_message").check();
  await tool("list_sends").check();
  await tool("get_send_status").check();
  await summary.getByText("群聊直发").waitFor();
  assert.doesNotMatch(await summary.innerText(), /单聊直发/);
  await tools.locator("summary").click();
  await shot("mcp-direct");
  await grant.click();
  await click("暂不复制");
  const client = await page.evaluate(() => window.mcp.clients[0]);
  assert.equal(client.can_group, true);
  assert.equal(client.can_draft, false);
  assert.equal(client.can_attach, false);
  assert.equal(client.can_members, false);
  assert.deepEqual(client.tools, [
    "send_message",
    "send_group_message",
    "list_sends",
    "get_send_status",
  ]);
  await modal.locator('.mcp-client-info small[title*="群聊直发"]').waitFor();
  await page.evaluate(() => {
    window.mcp.logs = [
      "send_group_message",
      "send_reply",
      "send_attachment",
      "retry_send",
      "create_action",
      "get_send_status",
      "list_sends",
    ].map((tool) => ({
      name: "历史客户端",
      tool,
      ok: true,
      at: Date.now(),
      count: 1,
    }));
  });
  await click("刷新 MCP 状态");
  await click("调用记录");
  const audit = modal.locator(".mcp-audit-rows");
  await audit.getByText(/历史客户端 · 发送群聊消息/).waitFor();
  assert.equal(await audit.getByText("调用成功", { exact: true }).count(), 5);
  assert.equal(await audit.getByText("返回 1 条", { exact: true }).count(), 2);
  for (const label of [
    "引用回复",
    "发送图片或文件",
    "重试群聊发送",
    "创建本机待办",
    "查询发送状态",
    "查看发送记录",
  ])
    await audit.getByText("历史客户端 · " + label).waitFor();
});

test("MCP 工具白名单、临时有效期和自定义续期，旧授权保留原时间", async (t) => {
  const { page, click, shot } = await screen(t);
  await page.setViewportSize({ width: 390, height: 844 });
  await click("返回主页");
  await page.emulateMedia({ colorScheme: "dark" });
  await page.evaluate(() => {
    window.mcp.enabled = true;
  });
  await click("设置");
  await click("AI 与 MCP");
  await click("新增客户端");
  await click("自定义");
  const modal = page.getByRole("dialog");
  const period = modal.getByLabel("授权有效期");
  const submit = modal.getByRole("button", { name: "授权并生成配置" });
  const tools = modal.locator(".mcp-tools");
  await modal.getByLabel("客户端名称").fill("待办助手");
  await modal.getByRole("checkbox", { name: /林清/ }).check();
  assert.equal(await period.inputValue(), "permanent");
  await tools.locator("summary").click();
  assert.equal(await tools.getByRole("checkbox").count(), 23);
  assert.equal(await tools.locator("input:checked").count(), 20);
  const tool = (name) =>
    tools.getByRole("checkbox", { name: new RegExp(name) });
  for (const key of [
    "list_pending_actions",
    "create_action",
    "wait_for_events",
  ])
    assert.equal(await tool(key).isChecked(), false);
  for (const key of [
    "get_new_messages",
    "list_mentions",
    "get_conversation_context",
    "get_transfer_status",
  ])
    assert.ok(await tool(key).isChecked());
  await click("清空选择");
  await modal.getByText(/至少选择一个工具/).waitFor();
  assert.ok(await submit.isDisabled());
  await tool("create_action").check();
  await tool("wait_for_events").check();
  assert.ok(await submit.isEnabled());
  assert.ok(await modal.evaluate((el) => el.scrollWidth <= el.clientWidth + 1));
  await shot("mcp-tool-policy");
  await tools.locator("summary").click();
  await period.selectOption("hour");
  const start = await page.evaluate(() => Date.now());
  await submit.click();
  await click("暂不复制");
  const current = () => page.evaluate(() => window.mcp.clients[0]);
  const created = await current();
  assert.equal(created.can_draft, false);
  assert.deepEqual(created.tools, ["create_action", "wait_for_events"]);
  assert.ok(
    created.expires_at >= start + 3600000 &&
      created.expires_at <= (await page.evaluate(() => Date.now() + 3600000)),
  );
  await modal.getByText(/自定义工具 2\/23/).waitFor();
  await click("编辑授权");
  assert.equal(await period.inputValue(), "custom");
  const save = modal.getByRole("button", { name: "保存授权" });
  await save.click();
  await modal.getByText("授权已更新").waitFor();
  assert.equal((await current()).expires_at, created.expires_at);
  for (const [mode, duration] of [
    ["day", 86400000],
    ["week", 604800000],
  ]) {
    await click("编辑授权");
    await period.selectOption(mode);
    const start = await page.evaluate(() => Date.now());
    await save.click();
    await modal.getByText("授权已更新").waitFor();
    const expires = (await current()).expires_at;
    assert.ok(
      expires >= start + duration &&
        expires <= (await page.evaluate((d) => Date.now() + d, duration)),
    );
  }
  await click("编辑授权");
  const at = modal.getByLabel("到期时间（本地）");
  await at.fill("2001-01-01T10:00");
  assert.ok(await save.isDisabled());
  await at.fill("2090-01-02T17:45");
  await tools.locator("summary").click();
  await click("恢复默认工具");
  await save.click();
  await modal.getByText("授权已更新").waitFor();
  const updated = await current();
  assert.equal(updated.tools, null);
  assert.equal(
    updated.expires_at,
    await page.evaluate(() => new Date("2090-01-02T17:45").getTime()),
  );
});

test("MCP 授权到期自动更新，按客户端诊断异常，长轮询不计平均耗时", async (t) => {
  const { page, click, shot } = await screen(t, 1, { clock: true });
  await page.evaluate(() => {
    Object.assign(window.mcp, {
      enabled: true,
      clients: [
        {
          id: "one",
          name: "工作助理",
          keys: ["a"],
          days: 7,
          connected: true,
          last_used: Date.now(),
        },
      ],
      logs: [
        {
          name: "工作助理",
          tool: "create_action",
          at: Date.now(),
          count: 0,
          ok: false,
          error: "工具未授权",
          elapsed_ms: 3,
        },
        {
          name: "工作助理",
          tool: "get_new_messages",
          at: Date.now(),
          count: 2,
          ok: true,
          error: null,
          elapsed_ms: 11,
        },
        {
          name: "工作助理",
          tool: "wait_for_events",
          at: Date.now(),
          count: 1,
          ok: true,
          error: null,
          elapsed_ms: 30000,
        },
        {
          name: "个人助理",
          tool: "list_mentions",
          at: Date.now(),
          count: 0,
          ok: false,
          error: "读取本机记录失败",
          elapsed_ms: 22,
        },
      ],
    });
  });
  await click("设置");
  await click("AI 与 MCP");
  const modal = page.getByRole("dialog");
  await modal.getByText("已连接", { exact: true }).waitFor();
  await page.evaluate(
    () => (window.mcp.clients[0].expires_at = Date.now() + 60_000),
  );
  await click("刷新 MCP 状态");
  assert.equal(await modal.getByText("已连接", { exact: true }).count(), 1);
  // The panel's expiry timer fires without another status refresh.
  await page.clock.fastForward(61_000);
  await modal.getByText("授权已到期", { exact: true }).waitFor();
  assert.equal(await modal.getByText("已连接", { exact: true }).count(), 0);
  await click("重置密钥");
  await modal.getByText(/旧密钥将立即失效，需换用新配置/).waitFor();
  await click("确认重置");
  await click("暂不复制");
  await modal.getByText("授权已到期", { exact: true }).waitFor();
  await click("配置检查");
  await modal.getByText("0 / 1 已连接").waitFor();
  await modal.getByText(/「工作助理」的授权已到期/).waitFor();
  await click("调用记录");
  await modal.getByLabel("筛选调用客户端").selectOption("工作助理");
  assert.deepEqual(
    await modal.locator(".mcp-audit-stats dd").allTextContents(),
    ["3", "1", "7 ms"],
  );
  await modal.getByText(/工作助理 · 订阅事件/).waitFor();
  await modal.getByLabel("仅看异常").check();
  await modal.getByText("工具未授权").waitFor();
  await modal.getByText(/在「编辑授权 → 工具权限」中核对/).waitFor();
  assert.equal(await modal.locator(".mcp-audit-rows .mcp-row").count(), 1);
  await shot("mcp-audit");
  await modal.getByLabel("筛选调用客户端").selectOption("个人助理");
  await modal.getByText("读取本机记录失败").waitFor();
  assert.deepEqual(
    await modal.locator(".mcp-audit-stats dd").allTextContents(),
    ["1", "1", "22 ms"],
  );
});

test("MCP 群附件直接查看结果，按同名成员重试且不再弹出审批", async (t) => {
  const { page, click } = await screen(t);
  await page.evaluate(() => {
    window.mcp.enabled = true;
    window.mcpSends = [
      {
        send_id: "group-report",
        client: "项目助手",
        name: "测试小组",
        protocol: "内网通原生群",
        created_at: Date.now(),
        text: "本轮测试附件",
        attachment: { name: "QG110.bin" },
        status: "partial",
        deliveries: [
          { id: "a", name: "晓雨", status: "sent", retryable: false },
          { id: "b", name: "晓雨", status: "offline", retryable: true },
          { id: "c", name: "小刚", status: "failed", retryable: true },
        ],
      },
    ];
  });
  await click("设置");
  await click("AI 与 MCP");
  await click("调用记录");
  await page.getByText("发送结果 · 1").click();
  await page.getByText("部分成功", { exact: true }).click();
  await page.getByText(/内网通原生群 · QG110.bin/).waitFor();
  assert.equal(await page.getByLabel("重试 晓雨（同名 1）").count(), 0);
  await page.getByLabel("重试 晓雨（同名 2）").check();
  await click("重试所选 1 人");
  await page.waitForFunction(() =>
    window.calls.some((c) => c.cmd === "mcp_retry_send"),
  );
  assert.deepEqual(
    await page.evaluate(() =>
      window.calls.filter((c) => c.cmd === "mcp_retry_send").map((c) => c.args),
    ),
    [{ sendId: "group-report", members: ["b"] }],
  );
  assert.equal(await page.getByText(/审批|确认重试/).count(), 0);
});
