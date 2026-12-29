import test from "node:test";
import assert from "node:assert/strict";
import { screen } from "../support/screen.mjs";

test("MCP 新客户端全部只读，无会话也能切换快捷授权，不选择成员和目录", async (t) => {
  const { page, click } = await screen(t);
  await page.setViewportSize({ width: 360, height: 640 });
  await click("返回主页");
  await page.evaluate(() => localStorage.setItem("test-empty-threads", "1"));
  await page.reload({ waitUntil: "networkidle" });
  await page.evaluate(() => (window.mcp.enabled = true));
  await click("设置");
  await click("AI 与 MCP");
  await click("新增客户端");
  const modal = page.getByRole("dialog");
  const active = (name) =>
    modal
      .getByRole("button", { name, exact: true })
      .getAttribute("aria-pressed");
  const grant = () => page.evaluate(() => window.mcp.clients[0]);
  await modal.getByLabel("客户端名称").fill("Codex");
  assert.equal(await active("全部只读"), "true");
  await click("自定义");
  await modal.getByText("暂无匹配的联系人或已加入的群聊").waitFor();
  await click("全部只读");
  await click("授权并生成配置");
  await click("暂不复制");
  await modal.getByText("全部会话 · 最近 7 天 · 只读").waitFor();
  const read = await grant();
  assert.equal(read.all_conversations, true);
  assert.equal(read.any_file, false);
  assert.equal(
    read.can_draft || read.can_group || read.can_attach || read.can_members,
    false,
  );
  assert.deepEqual(read.keys, []);
  await click("编辑授权");
  await click("快捷授权");
  await modal.getByText("仅用于可信客户端").waitFor();
  await modal.getByText(/含今后新增的会话/).waitFor();
  assert.equal(await modal.getByLabel("搜索授权会话").count(), 0);
  assert.equal(await modal.getByText("添加目录").count(), 0);
  assert.ok(await modal.evaluate((el) => el.scrollWidth <= el.clientWidth + 1));
  assert.deepEqual(await grant(), read);
  await click("保存授权");
  await modal.getByText("全部会话 · 最近 7 天 · 可发消息和文件").waitFor();
  assert.match(
    await modal
      .getByText("全部会话 · 最近 7 天 · 可发消息和文件")
      .getAttribute("title"),
    /单聊直发、群聊直发、本机文件直发、群成员读取/,
  );
  assert.deepEqual(await grant(), {
    ...read,
    can_draft: true,
    can_group: true,
    can_members: true,
    can_attach: true,
    any_file: true,
    roots: [],
  });
  assert.equal(
    await page.evaluate(() =>
      window.calls.some((c) => c.cmd === "mcp_pick_root"),
    ),
    false,
  );
  await click("编辑授权");
  assert.equal(await active("快捷授权"), "true");
  await click("全部只读");
  await click("保存授权");
  await modal.getByText("全部会话 · 最近 7 天 · 只读").waitFor();
  assert.deepEqual(await grant(), read);
});

test("MCP 自定义会话范围与附件目录各自独立，保存时忽略隐藏选择", async (t) => {
  const { page, click } = await screen(t);
  const modal = page.getByRole("dialog");
  const toggle = (name) => modal.getByRole("switch", { name }).click();
  const grant = () => page.evaluate(() => window.mcp.clients[0]);
  await page.evaluate(() => {
    window.mcp.enabled = true;
    window.nextRoot = "D:\\工作材料";
  });
  await click("设置");
  await click("AI 与 MCP");
  await click("新增客户端");
  await modal.getByLabel("客户端名称").fill("工作助手");
  await click("自定义");
  await toggle("允许直接发送单聊消息");
  await toggle("允许直接发送附件");
  await modal.getByRole("checkbox", { name: /林清/ }).check();
  await click("添加目录");
  await toggle("允许访问全部会话");
  await toggle("允许直接发送群聊消息");
  await click("授权并生成配置");
  await click("暂不复制");
  await modal
    .locator('.mcp-client-info small[title*="指定目录附件直发"]')
    .waitFor();
  const first = await grant();
  assert.equal(first.all_conversations, true);
  assert.equal(first.any_file, false);
  assert.deepEqual(first.keys, []);
  assert.deepEqual(
    first.roots.map((r) => r.path),
    ["D:\\工作材料"],
  );
  await click("编辑授权");
  await toggle("允许访问全部会话");
  await toggle("允许直接发送群聊消息");
  await modal.getByRole("checkbox", { name: /陈松/ }).check();
  await toggle("不限制附件目录");
  await click("保存授权");
  await modal
    .locator('.mcp-client-info small[title*="本机文件直发"]')
    .waitFor();
  const second = await grant();
  assert.equal(second.all_conversations, false);
  assert.equal(second.any_file, true);
  assert.deepEqual(second.keys, ["b"]);
  assert.deepEqual(second.roots, []);
  await click("编辑授权");
  await toggle("允许直接发送单聊消息");
  await click("保存授权");
  await modal.getByText(/1 个会话.*只读/).waitFor();
  assert.equal((await grant()).any_file, false);
});

test("MCP 旧版指定授权往返切换不会扩大范围，快捷授权须显式保存", async (t) => {
  const { page, click } = await screen(t);
  const modal = page.getByRole("dialog");
  await page.evaluate(() => {
    window.mcp.enabled = true;
    window.mcp.clients = [
      {
        id: "old",
        name: "旧版连接",
        keys: ["a"],
        days: 21,
        can_draft: true,
        can_attach: true,
        roots: [{ id: "dir-0", path: "D:\\示例" }],
        tools: ["send_attachment"],
      },
    ];
  });
  await click("设置");
  await click("AI 与 MCP");
  await click("编辑授权");
  await modal.getByText("D:\\示例").waitFor();
  await click("快捷授权");
  await modal.getByText(/保存后改用默认工具/).waitFor();
  await click("自定义");
  assert.ok(await modal.getByRole("checkbox", { name: /林清/ }).isChecked());
  await modal.getByText("D:\\示例").waitFor();
  await click("保存授权");
  await modal.getByText("授权已更新").waitFor();
  const stored = await page.evaluate(() => window.mcp.clients[0]);
  assert.equal(stored.all_conversations, false);
  assert.equal(stored.any_file, false);
  assert.deepEqual(stored.keys, ["a"]);
  assert.deepEqual(stored.tools, ["send_attachment"]);
  assert.equal(stored.roots[0].path, "D:\\示例");
  await click("编辑授权");
  await click("快捷授权");
  await click("保存授权");
  await modal.getByText(/全部会话 · 最近 21 天/).waitFor();
  await modal
    .locator('.mcp-client-info small[title*="本机文件直发"]')
    .waitFor();
  const updated = await page.evaluate(() => window.mcp.clients[0]);
  assert.equal(updated.id, "old");
  assert.equal(updated.tools, null);
  assert.deepEqual(updated.keys, []);
  assert.deepEqual(updated.roots, []);
});

test("MCP 管理按需加载、单独授权会话、配置只可复制一次、重置与撤销", async (t) => {
  const { page, click, shot } = await screen(t);
  await page.evaluate(() => {
    window.presence("chat");
    window.groupTransfer();
  });
  const modal = page.getByRole("dialog");
  const toggle = modal.getByRole("switch", { name: "本机 MCP 服务" });
  const add = modal.getByRole("button", { name: "新增客户端" });
  await click("设置");
  assert.equal(
    await page.evaluate(() => window.calls.some((c) => c.cmd === "mcp_status")),
    false,
  );
  await click("AI 与 MCP");
  await modal.getByText(/云端模型/).waitFor();
  assert.equal(await toggle.getAttribute("aria-checked"), "false");
  assert.ok(await add.isDisabled());
  await shot("mcp-off");
  await toggle.click();
  await add.click();
  await click("自定义");
  await modal.getByLabel("客户端名称").fill("本机助理");
  const submit = modal.getByRole("button", { name: "授权并生成配置" });
  assert.ok(await submit.isDisabled());
  const search = modal.getByRole("searchbox", { name: "搜索授权会话" });
  await search.fill("绘图");
  const group = modal.getByRole("checkbox", { name: /绘图小组/ });
  await group.check();
  await search.fill("htxz");
  await group.waitFor();
  assert.ok(await group.isChecked());
  await search.fill("李川");
  await modal.getByRole("checkbox", { name: /李川/ }).check();
  await search.fill("LQ 设计 pc-a");
  await modal.getByRole("checkbox", { name: /林清/ }).check();
  await search.fill("");
  await modal.getByLabel("最近天数").fill("91");
  assert.ok(await submit.isDisabled());
  await modal.getByLabel("最近天数").fill("30");
  await shot("mcp-add");
  await submit.click();
  await modal.getByText(/含访问密钥，只能复制一种格式/).waitFor();
  assert.ok(!(await modal.innerText()).includes("0".repeat(63)));
  assert.equal(await page.evaluate(() => window.copied), undefined);
  await click("复制 JSON");
  await modal.getByText(/已复制 JSON 配置/).waitFor();
  assert.equal(await modal.getByRole("button", { name: /^复制/ }).count(), 0);
  assert.equal(
    await page.evaluate(
      () =>
        JSON.parse(window.copied).mcpServers["utalk-12345678"].env
          .UTALK_MCP_TOKEN,
    ),
    "1".padStart(64, "0"),
  );
  const client = await page.evaluate(() => window.mcp.clients[0]);
  assert.equal(client.can_draft, false);
  assert.equal(client.tools, null);
  assert.equal(client.expires_at, null);
  assert.equal(client.action_keyword, null);
  assert.deepEqual(client.keys, [
    "room:nwt:" + "f".repeat(32),
    "192.0.2.13:2425",
    "a",
  ]);
  assert.equal(client.days, 30);
  await click("编辑授权");
  await group.uncheck();
  await click("保存授权");
  await modal.getByText("授权已更新").waitFor();
  assert.deepEqual(await page.evaluate(() => window.mcp.clients[0].keys), [
    "192.0.2.13:2425",
    "a",
  ]);
  await click("重置密钥");
  await click("确认重置");
  await click("复制 JSON");
  await modal.getByText(/已复制 JSON 配置/).waitFor();
  assert.equal(
    await page.evaluate(
      () =>
        JSON.parse(window.copied).mcpServers["utalk-12345678"].env
          .UTALK_MCP_TOKEN,
    ),
    "2".padStart(64, "0"),
  );
  await page.evaluate(() => {
    const m = window.mcp;
    Object.assign(m.clients[0], { last_used: Date.now(), connected: true });
    m.logs.push({
      at: Date.now(),
      name: m.clients[0].name,
      tool: "search_messages",
      ok: true,
      count: 1,
    });
  });
  await click("刷新 MCP 状态");
  await modal.getByText("已连接", { exact: true }).waitFor();
  await shot("mcp-clients");
  await click("调用记录");
  await modal.getByText(/本机助理 · 搜索消息/).waitFor();
  await modal.getByText("返回 1 条").waitFor();
  await click("授权客户端");
  await toggle.click();
  await modal.getByText(/已关闭/).waitFor();
  assert.equal(await modal.getByText("已连接", { exact: true }).count(), 0);
  await click("撤销授权");
  await click("取消");
  assert.equal(await page.evaluate(() => window.mcp.clients.length), 1);
  await click("撤销授权");
  await click("确认撤销");
  await modal.getByText("授权已撤销").waitFor();
  assert.deepEqual(await page.evaluate(() => window.mcp.clients), []);
});

test("MCP 缺少程序时保持停用，排除变更身份和未加入的群，窄窗口按引用定位", async (t) => {
  const { page, click, shot } = await screen(t);
  const modal = page.getByRole("dialog");
  await page.evaluate(() => {
    window.mcp.available = false;
    window.mcp.path = "D:/tools/" + "uTalk/".repeat(15) + "utalk-mcp.exe";
  });
  await page.setViewportSize({ width: 390, height: 844 });
  await click("返回主页");
  await click("设置");
  await click("AI 与 MCP");
  await modal.getByText(/找不到 MCP 程序/).waitFor();
  const toggle = modal.getByRole("switch", { name: "本机 MCP 服务" });
  assert.ok(await toggle.isDisabled());
  assert.ok(await modal.evaluate((el) => el.scrollWidth <= el.clientWidth + 1));
  await page.evaluate(() => {
    window.mcp.available = true;
    window.replaceDevice();
    window.invite();
  });
  await click("刷新 MCP 状态");
  await toggle.click();
  await click("新增客户端");
  await click("自定义");
  assert.equal(
    await modal.getByRole("checkbox", { name: /绘图小组|林清/ }).count(),
    0,
  );
  await modal.getByRole("checkbox", { name: /陈松/ }).check();
  await shot("mcp-small");
  assert.ok(await modal.evaluate((el) => el.scrollWidth <= el.clientWidth + 1));
  await click("取消");
  await click("消息定位");
  await modal.getByLabel("消息引用").fill("old-ref");
  await click("定位原消息");
  await modal.getByText(/引用已过期/).waitFor();
  await modal.getByLabel("消息引用").fill(" utalk:" + "a".repeat(32) + ":4 ");
  await shot("mcp-lookup");
  await click("定位原消息");
  await modal.waitFor({ state: "hidden" });
  await page.locator('.located[data-id="4"]').waitFor();
});

test("MCP 暗色小窗异常提示，防止重复授权和身份变更后误保存", async (t) => {
  const { page, click, shot } = await screen(t);
  await page.setViewportSize({ width: 760, height: 510 });
  await page.emulateMedia({ colorScheme: "dark" });
  await page.locator("html.dark").waitFor();
  await page.evaluate(() => {
    window.mcp.warning = "连接失败，请重启服务";
    window.mcp.clients = [
      {
        id: "a",
        name: "本机助理",
        keys: ["a"],
        days: 7,
        last_used: null,
        connected: false,
      },
    ];
  });
  await click("设置");
  await click("AI 与 MCP");
  const modal = page.getByRole("dialog");
  await modal.getByText("连接失败，请重启服务").waitFor();
  await shot("mcp-warning");
  await page.evaluate(() => (window.mcp.warning = null));
  await modal.getByRole("switch", { name: "本机 MCP 服务" }).click();
  await click("新增客户端");
  await click("自定义");
  await modal.getByLabel("客户端名称").fill("本机助理");
  await modal.getByText(/名称已存在/).waitFor();
  await modal.getByRole("checkbox", { name: /林清/ }).check();
  await modal.getByLabel("客户端名称").fill("工作助手");
  const search = modal.getByRole("searchbox", { name: "搜索授权会话" });
  await search.press("Enter");
  assert.equal(
    await page.evaluate(() => window.calls.some((c) => c.cmd === "mcp_grant")),
    false,
  );
  await page.evaluate(() => window.replaceDevice());
  await modal.getByText(/已选会话不可用/).waitFor();
  await modal.getByRole("checkbox", { name: /陈松/ }).check();
  const submit = modal.getByRole("button", { name: "授权并生成配置" });
  assert.ok(await submit.isDisabled());
  await click("移除这些会话");
  await shot("mcp-dark");
  assert.ok(await modal.evaluate((el) => el.scrollWidth <= el.clientWidth + 1));
  await submit.click();
  await click("暂不复制");
  assert.equal(await page.evaluate(() => window.copied), undefined);
  await modal.getByText("工作助手", { exact: true }).waitFor();
  assert.equal(await modal.getByRole("button", { name: /^复制/ }).count(), 0);
  await click("返回设置");
  await page.getByRole("group", { name: "设置分类" }).waitFor();
});

test("MCP 一键复制 Codex TOML 保留中文路径、空格和反斜线，重置只更换密钥", async (t) => {
  const { page, click, shot } = await screen(t);
  const modal = page.getByRole("dialog");
  await page.setViewportSize({ width: 390, height: 844 });
  await click("返回主页");
  await page.evaluate(() => {
    window.mcp.enabled = true;
    window.mcp.path = "C:\\工作软件\\uTalk Portable\\utalk-mcp.exe";
  });
  await click("设置");
  await click("AI 与 MCP");
  await click("新增客户端");
  await click("自定义");
  await modal.getByLabel("客户端名称").fill("Codex 本机");
  await modal.getByRole("checkbox", { name: /林清/ }).check();
  await click("授权并生成配置");
  await modal.getByText("~/.codex/config.toml", { exact: true }).waitFor();
  assert.ok(await modal.evaluate((el) => el.scrollWidth <= el.clientWidth + 1));
  await shot("mcp-copy");
  const expected = (serial) =>
    [
      "[mcp_servers.utalk-12345678]",
      'command = "C:\\\\工作软件\\\\uTalk Portable\\\\utalk-mcp.exe"',
      'args = ["--endpoint", "' + "a".repeat(32) + '"]',
      'env = { UTALK_MCP_TOKEN = "' + String(serial).padStart(64, "0") + '" }',
      "",
    ].join("\n");
  await click("复制 Codex TOML");
  await modal.getByText(/已复制，粘贴到 ~\/\.codex\/config\.toml/).waitFor();
  assert.equal(await page.evaluate(() => window.copied), expected(1));
  assert.equal(await modal.getByRole("button", { name: /^复制/ }).count(), 0);
  await click("重置密钥");
  await click("确认重置");
  await click("复制 Codex TOML");
  await modal.getByText(/已复制，粘贴到 ~\/\.codex\/config\.toml/).waitFor();
  assert.equal(await page.evaluate(() => window.copied), expected(2));
  await page.evaluate(() => (window.testServerName = "bad.section"));
  await click("重置密钥");
  await click("确认重置");
  await click("复制 Codex TOML");
  await modal.getByText(/无法生成 Codex 配置/).waitFor();
  assert.equal(await page.evaluate(() => window.copied), expected(2));
  assert.ok(!(await modal.innerText()).includes("0".repeat(63)));
});

test("MCP 配置检查不显示凭证，单聊直接发送默认关闭且不能仅授予群聊", async (t) => {
  const { page, click, shot } = await screen(t);
  const modal = page.getByRole("dialog");
  await page.evaluate(() => {
    window.mcp.enabled = true;
    window.groupTransfer();
  });
  await click("设置");
  await click("AI 与 MCP");
  await click("配置检查");
  await modal.getByText("D:/uTalk/utalk-mcp.exe").waitFor();
  await modal.getByText("0 / 0 已连接").waitFor();
  assert.ok(!(await modal.innerText()).includes("UTALK_MCP_TOKEN"));
  await shot("mcp-diagnostic");
  await click("授权客户端");
  await click("新增客户端");
  await click("自定义");
  await modal.getByLabel("客户端名称").fill("单聊助理");
  const toggle = modal.getByRole("switch", { name: "允许直接发送单聊消息" });
  const submit = modal.getByRole("button", { name: "授权并生成配置" });
  await modal.getByRole("checkbox", { name: /绘图小组/ }).check();
  assert.equal(await toggle.getAttribute("aria-checked"), "false");
  await toggle.click();
  await modal.getByText(/单聊直发需至少选择一个联系人/).waitFor();
  assert.ok(await submit.isDisabled());
  await modal.getByRole("checkbox", { name: /林清/ }).check();
  await submit.click();
  await click("暂不复制");
  assert.equal(
    await page.evaluate(() => window.mcp.clients[0].can_draft),
    true,
  );
  await click("编辑授权");
  assert.equal(await toggle.getAttribute("aria-checked"), "true");
  await toggle.click();
  await click("保存授权");
  await modal.getByText("授权已更新").waitFor();
  assert.equal(
    await page.evaluate(() => window.mcp.clients[0].can_draft),
    false,
  );
  await modal.getByText(/个会话 · 最近 7 天 · 只读/).waitFor();
});

test("MCP 旧授权仅含已移除工具时保持零权限，可按需开启单聊直发", async (t) => {
  const { page, click } = await screen(t);
  const modal = page.getByRole("dialog");
  await page.evaluate(() => {
    window.mcp.enabled = true;
    window.mcp.clients = [
      { id: "old", name: "旧助手", keys: ["a"], days: 7, tools: [] },
    ];
  });
  await click("设置");
  await click("AI 与 MCP");
  await modal.getByText(/无可用工具/).waitFor();
  await click("编辑授权");
  await modal.getByText(/旧授权的工具已移除/).waitFor();
  const save = modal.getByRole("button", { name: "保存授权" });
  assert.ok(await save.isDisabled());
  const toggle = modal.getByRole("switch", { name: "允许直接发送单聊消息" });
  assert.equal(await toggle.getAttribute("aria-checked"), "false");
  await toggle.click();
  await modal.getByText(/部分发送权限缺少对应工具/).waitFor();
  await modal.locator(".mcp-tools summary").click();
  await modal.getByRole("checkbox", { name: /send_message/ }).check();
  await modal.locator(".mcp-grant-summary").getByText("单聊直发").waitFor();
  await save.click();
  await modal.getByRole("button", { name: "编辑授权" }).waitFor();
  const client = await page.evaluate(() => window.mcp.clients[0]);
  assert.equal(client.can_draft, true);
  assert.deepEqual(client.tools, ["send_message"]);
  assert.equal(client.can_group, false);
  assert.equal(client.can_attach, false);
});
