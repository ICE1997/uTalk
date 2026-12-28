import test from "node:test";
import assert from "node:assert/strict";
import { screen } from "../support/screen.mjs";

test("MCP 关键词直接创建本机待办，不遮挡新消息", async (t) => {
  const { page, click, edit } = await screen(t);
  await page.evaluate(() => {
    window.mcp.enabled = true;
  });
  const modal = page.getByRole("dialog");
  await click("设置");
  await click("AI 与 MCP");
  await click("新增客户端");
  await click("自定义");
  await modal.getByLabel("客户端名称").fill("待办助手");
  await modal.getByRole("checkbox", { name: /林清/ }).check();
  const tools = modal.locator(".mcp-tools");
  await tools.locator("summary").click();
  await tools.getByRole("checkbox", { name: /create_action/ }).check();
  await tools.getByRole("checkbox", { name: /wait_for_events/ }).check();
  await tools.locator("summary").click();
  await modal.getByLabel("待办关键词（选填）").fill("请跟进");
  await modal.getByText(/解锁时收到匹配的消息即创建待办/).waitFor();
  await modal.getByText(/可直接创建待办/).waitFor();
  await click("授权并生成配置");
  await click("暂不复制");
  await modal.locator('.mcp-client-info small[title*="关键词规则"]').waitFor();
  const client = await page.evaluate(() => window.mcp.clients[0]);
  assert.equal(client.can_draft, false);
  assert.equal(client.can_group, false);
  assert.equal(client.action_keyword, "请跟进");
  await page.keyboard.press("Escape");
  await modal.waitFor({ state: "detached" });
  await edit.fill("正在整理跟进事项");
  await page.evaluate(() => {
    const incoming = "请跟进明天的项目进度";
    window.mcpMessage(89, incoming, false);
    // The rule runs in Rust. Its desktop event refreshes the shared reminders list.
    window.mcpAction(89, incoming);
  });
  await page.locator('.line[data-id="89"]').waitFor();
  assert.equal(await modal.count(), 0);
  assert.equal(await page.locator(".draft-toast, .due-toast").count(), 0);
  assert.equal(await edit.textContent(), "正在整理跟进事项");
  await click("消息提醒");
  await modal
    .getByText("请跟进明天的项目进度", { exact: true })
    .first()
    .waitFor();
  await modal.getByText(/无截止时间/).waitFor();
  await click("完成待办");
  await modal.getByText(/暂无提醒/).waitFor();
  assert.equal(
    await page.evaluate(() =>
      window.calls.some(({ cmd }) =>
        [
          "send_message",
          "send_composition",
          "mcp_approve",
          "mcp_drafts",
        ].includes(cmd),
      ),
    ),
    false,
  );
});

test("MCP 关键词规则需三项工具，撤掉任一项或留空都会清除", async (t) => {
  const { page, click, shot } = await screen(t);
  await page.evaluate(() => {
    window.mcp.enabled = true;
  });
  await click("设置");
  await click("AI 与 MCP");
  await click("新增客户端");
  await click("自定义");
  const modal = page.getByRole("dialog");
  const tools = modal.locator(".mcp-tools");
  const keyword = modal.getByLabel("待办关键词（选填）");
  const toggle = (name) =>
    tools.getByRole("checkbox", { name: new RegExp(name) });
  const grant = modal.getByRole("button", { name: "授权并生成配置" });
  const stored = () =>
    page.evaluate(() => window.mcp.clients[0].action_keyword);
  await modal.getByLabel("客户端名称").fill("项目助手");
  await modal.getByRole("checkbox", { name: /林清/ }).check();
  assert.equal(await keyword.count(), 0);
  await tools.locator("summary").click();
  await toggle("create_action").check();
  assert.equal(await keyword.count(), 0);
  await toggle("wait_for_events").check();
  assert.equal(await keyword.inputValue(), "");
  await keyword.fill("🙂".repeat(33));
  assert.ok(await grant.isDisabled());
  await keyword.fill("🙂".repeat(32));
  assert.ok(await grant.isEnabled());
  for (const key of ["wait_for_events", "create_action", "get_new_messages"]) {
    await keyword.fill("跟进");
    await toggle(key).uncheck();
    assert.equal(await keyword.count(), 0);
    await toggle(key).check();
    assert.equal(await keyword.inputValue(), "");
  }
  await tools.locator("summary").click();
  await keyword.fill("  跟进  ");
  await shot("mcp-keyword");
  await grant.click();
  await click("暂不复制");
  assert.equal(await stored(), "跟进");
  await click("编辑授权");
  assert.equal(await keyword.inputValue(), "跟进");
  await keyword.fill("   ");
  await click("保存授权");
  await modal.getByText("授权已更新").waitFor();
  assert.equal(await stored(), null);
  await click("编辑授权");
  await keyword.fill("项目确认");
  await click("保存授权");
  await modal.getByText("授权已更新").waitFor();
  assert.equal(await stored(), "项目确认");
  await click("编辑授权");
  await tools.locator("summary").click();
  await toggle("get_new_messages").uncheck();
  await click("保存授权");
  await modal.getByText("授权已更新").waitFor();
  assert.equal(await stored(), null);
});

test("MCP 本机待办可定位原消息，完成无截止时间的待办不会清除同一消息的提醒", async (t) => {
  const { page, click, menu, entry, shot } = await screen(t);
  await menu(4);
  await entry("稍后提醒");
  await click("5 分钟后");
  await page.getByRole("dialog").waitFor({ state: "detached" });
  await page.evaluate(() => window.mcpAction(4, "周五前发送第一版"));
  const modal = page.getByRole("dialog");
  await click("消息提醒");
  await modal.getByText("消息提醒与待办").waitFor();
  await modal.getByText(/无截止时间/).waitFor();
  assert.equal(await modal.locator(".phrase-insert").count(), 2);
  await shot("mcp-local-action");
  await modal.getByText("周五前发送第一版").click();
  await page.locator('.located[data-id="4"]').waitFor();
  await click("消息提醒");
  await click("完成待办");
  await modal.getByText("周五前发送第一版").waitFor({ state: "detached" });
  assert.deepEqual(
    await page.evaluate(
      () => window.calls.filter((c) => c.cmd === "mark_message").at(-1).args,
    ),
    { key: "a", id: 4, change: { kind: "finish_action" } },
  );
  assert.equal(await modal.locator(".phrase-insert").count(), 1);
  await click("完成提醒");
  await modal.getByText(/暂无提醒/).waitFor();
});
