import test from "node:test";
import assert from "node:assert/strict";
import { screen } from "../support/screen.mjs";

test("托盘未读通知不打断草稿，清空输入后可定位未读会话", async (t) => {
  const { page, edit, listMenu } = await screen(t);
  await edit.fill("编辑中的消息");
  await page.evaluate(() => {
    window.receiveNwt("未读提醒");
    window.openUnread();
  });
  await page.getByLabel("最近会话").waitFor();
  assert.equal((await edit.innerText()).trim(), "编辑中的消息");
  await edit.fill("");
  await page.evaluate(() => window.openUnread());
  await page.waitForFunction(async () => {
    const { useSession } = await import("/src/stores/session.ts");
    return useSession.getState().selected === "b";
  });
});

test("断开连接期间发起的定位迟到时不能重新选中旧会话", async (t) => {
  const { page, listMenu } = await screen(t);
  const result = await page.evaluate(async () => {
    const { useSession } = await import("/src/stores/session.ts");
    const { networkApi } = await import("/src/api/network.ts");
    const { messageApi } = await import("/src/api/messages.ts");
    const { disconnect, locate } = useSession.getState();
    const reset = networkApi.disconnect;
    for (const fail of [false, true]) {
      networkApi.disconnect = fail
        ? async () => {
            throw Error("断开失败");
          }
        : reset;
      let finish;
      messageApi.around = () =>
        new Promise((resolve) => {
          finish = resolve;
        });
      const closing = disconnect();
      const locating = locate("b", 23);
      await closing;
      finish({ messages: [], more: false });
      await locating;
      const { selected, anchor, loading } = useSession.getState();
      if (selected || anchor || loading) return { selected, anchor, loading };
    }
    return null;
  });
  assert.equal(result, null);
});

test("会话增强：姓名拼音、首字母、设备和部门联合搜索，群聊也可查找", async (t) => {
  const { page, click, listMenu } = await screen(t);
  const search = page.getByLabel("搜索联系人或 IP");
  const list = page.getByLabel("联系人列表");
  await search.fill("LQ 设计 PC-A");
  await list.getByText("陈松").waitFor({ state: "hidden" });
  await list.getByText("林清").waitFor();
  await search.fill("chensong yf pc-b");
  await list.getByText("陈松").waitFor();
  assert.equal(await list.locator(".person").count(), 1);
  await search.fill("chensong 设计");
  await list.getByText("未找到联系人").waitFor();
  await page.evaluate(() => window.groupMention());
  await click("群聊");
  await page.getByLabel("搜索群聊").fill("htxz");
  await page.getByLabel("群聊列表").getByText("绘图小组").waitFor();
  await click("会话");
  await page.getByLabel("搜索会话").fill("huituxiaozu");
  const recent = page.getByLabel("最近会话");
  await recent.getByText("林清", { exact: true }).waitFor({ state: "hidden" });
  await recent.getByText("绘图小组").waitFor();
  await page.getByLabel("搜索会话").fill("lq pc-a");
  await recent.getByText("林清", { exact: true }).waitFor();
  assert.equal(await recent.locator(".person").count(), 1);
});

test("会话增强：未读和提及筛选，待处理随单聊和群聊待发送事件更新", async (t) => {
  const { page, click, shot, edit, listMenu } = await screen(t);
  await page.evaluate(() => {
    const key = window.groupMention();
    window.receiveNwt("1");
    window.outbox = [{ key: "b" }];
    window.roomTasks = [{ key }];
  });
  await click("会话");
  const recent = page.getByLabel("最近会话");
  await listMenu();
  await click("只看未读");
  assert.deepEqual(await recent.locator("strong").allTextContents(), [
    "绘图小组",
    "陈松",
  ]);
  await listMenu();
  await click("只看 @ 我");
  await recent.getByText("[有人 @ 我]").waitFor();
  assert.equal(await recent.locator(".person").count(), 1);
  await listMenu();
  await click("只看待处理");
  await recent.getByText("[待发送]").nth(1).waitFor();
  await shot("chat-filter");
  const reads = () =>
    page.evaluate(
      () => window.calls.filter((c) => c.cmd === "queued_thread_keys").length,
    );
  const before = await reads();
  assert.ok(before > 0);
  assert.equal(
    await page.evaluate(() =>
      window.calls.some(
        (c) =>
          c.cmd === "all_queued" ||
          (c.cmd === "room_text_tasks" && !c.args?.key),
      ),
    ),
    false,
  );
  await page.evaluate(() => window.receiveNwt("2"));
  await recent.locator(".unread").filter({ hasText: "2" }).waitFor();
  assert.equal(await reads(), before);
  await page.evaluate(() => {
    window.outbox = [];
    window.roomTasks = [];
    window.queueChanged();
  });
  await recent.getByText("暂无待处理会话").waitFor();
  await page.evaluate(() => window.groupTransfer());
  await recent.getByText("[传输异常]").waitFor();
  await edit.fill("还需补充的草稿");
  await recent.getByText("[草稿]").waitFor();
  await page.emulateMedia({ colorScheme: "dark" });
  await page.locator("html.dark").waitFor();
  await page.setViewportSize({ width: 390, height: 680 });
  await click("返回主页");
  await click("会话");
  await listMenu();
  assert.ok(
    await page
      .getByRole("group", { name: "列表选项" })
      .evaluate(
        (el) =>
          el.scrollWidth <= el.clientWidth &&
          el.getBoundingClientRect().right <= innerWidth,
      ),
  );
  await click("全部会话");
  await recent.getByText("林清", { exact: true }).waitFor();
  await shot("chat-filter-narrow");
});

test("会话增强：1800 条会话按可视区域渲染，支持键盘跳转和全量检索", async (t) => {
  const { page, click, shot, listMenu } = await screen(t);
  await page.evaluate(() => localStorage.setItem("test-many-threads", "1"));
  await page.reload({ waitUntil: "networkidle" });
  await click("会话");
  const list = page.getByLabel("最近会话");
  const rows = list.locator(".person");
  await list.getByText("项目1799").waitFor();
  assert.ok((await rows.count()) < 50);
  await rows.first().press("End");
  await list.getByText("项目0000").waitFor();
  await shot("chat-window");
  await page.getByLabel("搜索会话").fill("xm0421");
  await list.getByText("项目0421").waitFor();
  assert.equal(await rows.count(), 1);
  await page.getByLabel("搜索会话").clear();
  await list.getByText("项目1799").waitFor();
  assert.ok((await rows.count()) < 50);
});

test("会话增强：多部门共用滚动窗口，按部门和设备检索未渲染的联系人", async (t) => {
  const { page, click, listMenu } = await screen(t);
  await page.evaluate(() => {
    const people = Array.from({ length: 1024 }, (_, i) => ({
      key: "dept-" + i,
      last_seen: Date.now() - i * 10000,
      peer: {
        addr: "192.0." + Math.floor(i / 250) + "." + ((i % 250) + 1) + ":2425",
        client: "内网通",
        user: "",
        host: "PC-" + i,
        charset: "Gbk",
        discovery_only: true,
        nick: "成员" + i,
        group: "总部/研发" + Math.floor(i / 4),
      },
    }));
    localStorage.setItem("test-roster", JSON.stringify(people));
  });
  await page.reload({ waitUntil: "networkidle" });
  await click("联系人");
  const list = page.getByLabel("联系人列表");
  await list.getByTitle("总部 · 在线 0 人，共 1024 人").waitFor();
  assert.ok((await list.locator(".person").count()) < 50);
  await page.getByLabel("搜索联系人或 IP").fill("yf255 pc1023");
  await list.getByText("成员1023").waitFor();
  assert.equal(await list.locator(".person").count(), 1);
});

test("手动标记未读、首条未读定位和全部已读", async (t) => {
  const { page, click, entry, shot, listMenu } = await screen(t);
  await click("会话");
  await page
    .getByLabel("最近会话")
    .getByText("林清", { exact: true })
    .click({ button: "right" });
  await click("标记未读");
  const all = page.getByRole("button", { name: "全部标为已读" });
  await listMenu();
  await click("全部标为已读");
  await listMenu();
  assert.equal(await all.isDisabled(), true);
  await page.keyboard.press("Escape");
  await page.evaluate(() => {
    window.receiveNwt("1");
    window.receiveNwt("2");
  });
  await page.getByLabel("最近会话").getByText("陈松", { exact: true }).click();
  await page.getByText("以下为未读消息").waitFor();
  await click("跳到首条未读");
  await shot("unread");
});

test("拖动分栏、置顶排序与搜索结果跳转", async (t) => {
  const { page, click, shot, listMenu } = await screen(t);
  const divider = page.getByRole("separator", { name: "调整列表宽度" });
  const box = await divider.boundingBox();
  await page.mouse.move(box.x + 4, 280);
  await page.mouse.down();
  await page.mouse.move(box.x + 54, 280, { steps: 3 });
  await page.mouse.up();
  assert.equal(await page.locator("aside").evaluate((e) => e.offsetWidth), 350);
  await divider.press("ArrowLeft");
  assert.equal(await page.locator("aside").evaluate((e) => e.offsetWidth), 338);
  await divider.press("Enter");
  await click("搜索聊天记录");
  const query = page.getByLabel("查找当前会话");
  await query.fill("排期");
  await click("下个搜索结果");
  await page.locator('.line[data-match="true"]').waitFor();
  const first = await page
    .locator('.line[data-match="true"]')
    .getAttribute("data-id");
  await query.press("Enter");
  assert.notEqual(
    await page.locator('.line[data-match="true"]').getAttribute("data-id"),
    first,
  );
  await click("关闭搜索");
  for (const name of ["陈松", "林清"]) {
    await page.getByLabel("联系人列表").getByText(name).click();
    await page.getByRole("button", { name: "发消息", exact: true }).click();
    await click("联系人资料");
    await click("置顶会话");
    await click("保存资料");
    await page.getByRole("dialog").waitFor({ state: "hidden" });
  }
  await click("会话");
  const rows = page.getByLabel("最近会话").locator(".person");
  await rows.nth(1).waitFor();
  const initial = await rows.locator("strong").allTextContents();
  const a = await rows.first().boundingBox(),
    b = await rows.nth(1).boundingBox();
  await page.mouse.move(a.x + 35, a.y + 25);
  await page.mouse.down();
  await page.mouse.move(b.x + 35, b.y + 25, { steps: 8 });
  await page.mouse.up();
  assert.deepEqual(await rows.locator("strong").allTextContents(), [
    initial[1],
    initial[0],
  ]);
  assert.equal(await page.locator('[data-drop="true"]').count(), 0);
  await shot("recent");
  await rows.first().press("Alt+ArrowDown");
  assert.deepEqual(await rows.locator("strong").allTextContents(), initial);
});

test("列表选项可用按钮和键盘打开，刷新列表不抢焦点", async (t) => {
  const { page, click } = await screen(t);
  const more = page.getByRole("button", { name: "列表选项" });
  const menu = page.getByRole("group", { name: "列表选项" });
  await click("联系人");
  await more.click();
  await menu.waitFor();
  assert.equal(await more.getAttribute("aria-expanded"), "true");
  const refresh = menu.getByRole("button", { name: "刷新联系人" });
  await refresh.focus();
  // Presence updates re-render the list while the menu stays open.
  await page.evaluate(() => window.peerOffline("b"));
  await page.getByText("0 / 1", { exact: true }).waitFor();
  assert.ok(await refresh.evaluate((el) => el === document.activeElement));
  await page.keyboard.press("Escape");
  await menu.waitFor({ state: "hidden" });
  assert.ok(await more.evaluate((el) => el === document.activeElement));
  await more.click();
  await more.click();
  await menu.waitFor({ state: "hidden" });
  await click("会话");
  const row = page.getByLabel("最近会话").getByRole("button", { name: /林清/ });
  await row.focus();
  await page.keyboard.press("Shift+F10");
  await menu.getByRole("button", { name: "标记未读" }).waitFor();
  assert.ok(
    await menu
      .getByRole("button", { name: "标记未读" })
      .evaluate((el) => el === document.activeElement),
  );
  await page.keyboard.press("Escape");
  await menu.waitFor({ state: "hidden" });
  assert.ok(await row.evaluate((el) => el === document.activeElement));
  // A draft-only row has nothing to mark unread; its menu still closes.
  await page.evaluate(() => window.echoOnline());
  await click("联系人");
  await page.getByLabel("联系人列表").getByText("回声助手").click();
  await click("发消息");
  await page.getByLabel("输入消息").fill("草稿");
  await click("会话");
  const echo = page
    .getByLabel("最近会话")
    .getByRole("button", { name: /回声助手/ });
  await echo.press("ContextMenu");
  await menu.waitFor();
  assert.ok(await menu.getByRole("button", { name: "标记未读" }).isDisabled());
  await page.keyboard.press("Escape");
  await menu.waitFor({ state: "hidden" });
  await echo.click({ button: "right" });
  await menu.waitFor();
  await page.mouse.click(700, 400);
  await menu.waitFor({ state: "hidden" });
  // Right-clicking a contact shows no browser menu and no list menu.
  await click("联系人");
  const contact = page.getByLabel("联系人列表").getByText("林清").first();
  const prevented = await contact.evaluate((el) => {
    const event = new MouseEvent("contextmenu", {
      bubbles: true,
      cancelable: true,
    });
    el.dispatchEvent(event);
    return event.defaultPrevented;
  });
  assert.ok(prevented);
  assert.equal(await menu.count(), 0);
});
