import test from "node:test";
import assert from "node:assert/strict";
import { screen } from "../support/screen.mjs";

test("全局、群发和建群按同一组拼音、备注、分组和 IP 组合查找，保留收件资格", async (t) => {
  const { page, click, listMenu } = await screen(t);
  await page.evaluate(async () => {
    const { useSession } = await import("/src/stores/session.ts");
    const { peers } = useSession.getState();
    useSession.setState({
      peers: {
        ...peers,
        a: { ...peers.a, details: { alias: "小林", category: "产品组" } },
      },
    });
  });
  const query = "ＬＱ xiaolin cpz 设 192.0.2.11";
  const dialog = page.getByRole("dialog");
  await page.keyboard.press("Control+k");
  const global = dialog.getByLabel("全局搜索");
  await global.fill(query);
  const result = dialog
    .locator("button.result-row")
    .filter({ hasText: "小林" });
  await result.waitFor();
  await dialog.getByRole("button", { name: "联系人" }).click();
  await result.waitFor();
  await global.fill(query + " 研发");
  await dialog.getByText("未找到匹配的内容").waitFor();
  await page.keyboard.press("Escape");
  await click("群聊");
  await listMenu();
  await click("群发消息");
  const field = dialog.getByLabel("搜索可选联系人");
  const names = dialog.locator(".room-row strong");
  await field.fill(query);
  await names.getByText("小林").waitFor();
  assert.deepEqual(await names.allTextContents(), ["小林"]);
  await dialog.getByLabel("按分组选择").selectOption({ label: "研发" });
  await dialog.getByText("暂无匹配的收件人").waitFor();
  await field.fill("cs pc-b");
  await names.getByText("陈松").waitFor();
  await page.evaluate(() => window.peerOffline("b"));
  await dialog.getByText("暂无匹配的收件人").waitFor();
  await page.evaluate(() => window.peerOnline("b"));
  await page.keyboard.press("Escape");
  await click("创建群聊");
  await field.fill(query);
  await names.getByText("小林").waitFor();
  // 普通 IPMsg 设备可以接收群发，不能加入 uTalk 或内网通原生群。
  await field.fill("cs pc-b");
  await dialog
    .getByText(/暂无匹配的在线群聊联系人|暂无支持原生群聊的在线设备/)
    .waitFor();
});

test("大部门里检索完整名单，中文输入法完成组词后按最终文字查找", async (t) => {
  const { page, listMenu } = await screen(t);
  await page.evaluate(async () => {
    const { useSession } = await import("/src/stores/session.ts");
    const peers = { ...useSession.getState().peers };
    for (let i = 0; i < 1200; i++) {
      const key = "large-" + i;
      peers[key] = {
        ...peers.b,
        key,
        host: "unit-" + i,
        group: "总公司/生产部",
        nick: "职工" + i,
        addr: "192.0." + Math.floor(i / 240) + "." + ((i % 240) + 1) + ":2425",
      };
    }
    useSession.setState({ peers });
  });
  await page.keyboard.press("Control+k");
  const dialog = page.getByRole("dialog");
  await dialog.getByRole("button", { name: "联系人" }).click();
  const field = dialog.getByLabel("全局搜索");
  await field.fill("scb zg1199 unit1199");
  const result = dialog.locator("button.result-row");
  // Spelled words narrow the list once the pinyin table has loaded.
  await page.waitForFunction(
    () => document.querySelectorAll("button.result-row").length === 1,
  );
  await result.filter({ hasText: "职工1199" }).waitFor();
  await field.clear();
  // IME composition can only be driven through Chromium's DevTools protocol.
  if (page.context().browser().browserType().name() !== "chromium") return;
  const cdp = await page.context().newCDPSession(page);
  await cdp.send("Input.imeSetComposition", {
    text: "linqing",
    selectionStart: 7,
    selectionEnd: 7,
  });
  await cdp.send("Input.insertText", { text: "林清" });
  await cdp.detach();
  await result.filter({ hasText: "林清" }).waitFor();
  assert.equal(await field.inputValue(), "林清");
  assert.equal(await result.count(), 1);
});

test("转发支持拼音，排除当前会话、无稳定身份的离线设备和消息正文", async (t) => {
  const { page, menu, entry, listMenu } = await screen(t);
  await page.evaluate(() => window.groupTransfer());
  await menu(4);
  await entry("转发");
  const field = page.getByLabel("搜索收件人");
  const rows = page.locator(".recipient-list");
  await field.fill("lq pc-a");
  await rows.getByText(/暂无匹配/).waitFor();
  await field.fill("chensong yf pc-b");
  await rows.getByText("陈松").waitFor();
  await page.evaluate(() => window.peerOffline("b"));
  await rows.getByText(/暂无匹配/).waitFor();
  await field.fill("HTXZ");
  await rows.getByText("绘图小组").waitFor();
  await field.fill("项目资料.zip");
  await rows.getByText(/暂无匹配/).waitFor();
});

test("仅发现的内网通设备不开放发送，收到有效名片才允许待发，互通后合并联系人并按上级部门筛选", async (t) => {
  const { page, click, shot, listMenu } = await screen(t);
  const list = page.getByLabel("联系人列表");
  await page.evaluate(() => window.presence("device"));
  await list.getByText("192.0.2.13", { exact: true }).click();
  await page.getByText(/已发现内网通设备/).waitFor();
  assert.equal(await page.getByLabel("输入消息").count(), 0);
  await shot("device");
  await page.evaluate(() => window.presence("native"));
  await list.getByText("李川").waitFor();
  await page.getByText("已收到内网通名片").waitFor();
  await list.getByText("在线 · 仅名片 · 192.0.2.13").waitFor();
  await page.getByLabel("输入消息").waitFor();
  assert.equal(await list.locator(".person").count(), 3);
  assert.equal(
    await page.evaluate(() =>
      window.calls.some((c) =>
        ["send_message", "enqueue_text"].includes(c.cmd),
      ),
    ),
    false,
  );
  await shot("native");
  await page.evaluate(() => window.presence("ready"));
  await page.getByLabel("输入消息").waitFor();
  await list.getByText("李川").waitFor();
  assert.equal(await list.locator(".person").count(), 3);
  await list.locator(".department-heading").filter({ hasText: "总部" }).click();
  assert.equal(await list.getByText("李川").count(), 0);
  await listMenu();
  await page.getByLabel("按分组筛选").selectOption({ label: "总部/研发" });
  await list.getByText("李川").waitFor();
  assert.equal(await list.locator(".person").count(), 1);
  await page.evaluate(() => window.presence("gone"));
  await list.getByText(/离线 · 192.0.2.13/).waitFor();
  await click("群聊");
  await listMenu();
  await click("群发消息");
  const recipient = page
    .getByRole("dialog")
    .locator(".room-row")
    .filter({ hasText: "李川" });
  await recipient.getByText("离线").waitFor();
  await recipient.click();
  await page.getByLabel("群发文字").fill("离线名片");
  await click("下一步");
  await click("确认群发");
  await page.getByText("已加入待发 1 项").waitFor();
});

test("同一设备换址后自动合并历史、草稿、置顶和待发", async (t) => {
  const { page, edit, shot } = await screen(t);
  const uid = "a".repeat(32);
  const [from, to] = ["192.0.2.13:2425", "192.0.2.22:2425"].map(
    (a) => "nwt:" + a + ":" + uid,
  );
  await page.evaluate(() => window.newAddress(true));
  await page.getByLabel("联系人列表").getByText("赵凡").click();
  await edit.fill("旧地址草稿");
  await page.waitForFunction((key) => localStorage["utalk.draft." + key], from);
  await page.evaluate(async (key) => {
    const { useAppearance } = await import("/src/stores/appearance.ts");
    useAppearance.getState().reorder([key]);
    window.outbox = [
      { id: 1, key, body: "离线待发", state: "waiting", reply: null },
    ];
    window.queueChanged(key);
    window.peerOffline(key);
  }, from);
  await page.locator(".queued-line").getByText("离线待发").waitFor();
  await page.evaluate(async (key) => {
    window.newAddress(false);
    const { useSession } = await import("/src/stores/session.ts");
    const { useDrafts } = await import("/src/stores/drafts.ts");
    useDrafts.getState().update(useSession.getState().peers[key], "新地址草稿");
  }, to);
  assert.equal(await page.getByText("核对合并").count(), 0);
  await page.evaluate(() =>
    window.relocate("192.0.2.13:2425", "192.0.2.22:2425"),
  );
  await page
    .locator(".bubble")
    .filter({ hasText: "旧地址的记录" })
    .first()
    .waitFor();
  await page.locator(".queued-line").getByText("离线待发").waitFor();
  await edit.filter({ hasText: "旧地址草稿" }).first().waitFor();
  await shot("address-auto-move");
  const state = await page.evaluate(async () => {
    const { useAppearance } = await import("/src/stores/appearance.ts");
    const { useView } = await import("/src/stores/session.ts");
    return {
      selected: useView.getState().selected,
      pins: useAppearance.getState().pins,
      drafts: Object.keys(localStorage).filter((n) =>
        n.startsWith("utalk.draft.nwt:"),
      ),
      calls: window.calls.filter((c) => c.cmd === "merge_native").length,
    };
  });
  assert.equal(state.selected, to);
  assert.deepEqual(state.pins, [to]);
  assert.deepEqual(state.drafts, ["utalk.draft." + to]);
  assert.equal(state.calls, 0);
  const draft = await page.evaluate(
    (key) => JSON.parse(localStorage["utalk.draft." + key]).text,
    to,
  );
  assert.equal(draft, "新地址草稿\n旧地址草稿");
  // The banner waits for the automatic merge and never appears after it.
  await page.waitForTimeout(1600);
  assert.equal(await page.getByText("核对合并").count(), 0);
});

test("换址合并后会话里留一行换址记录，重新打开仍在", async (t) => {
  const { page, shot } = await screen(t);
  const list = page.getByLabel("联系人列表");
  const line = page.locator(".messages .relocation-line");
  await page.evaluate(() => window.newAddress(true));
  await list.getByText("赵凡").click();
  await page.locator(".bubble").filter({ hasText: "旧地址的记录" }).waitFor();
  assert.equal(await line.count(), 0);
  await page.evaluate(() => {
    window.newAddress(false);
    window.relocate("192.0.2.13:2425", "192.0.2.22:2425");
  });
  await line.waitFor();
  assert.deepEqual(await line.allTextContents(), [
    "已从 192.0.2.13 换到 192.0.2.22",
  ]);
  // A quiet line after the merged messages: no message tools, no checkbox.
  const order = await page
    .locator(".messages")
    .evaluate((root) =>
      [...root.querySelectorAll(".bubble, .relocation-line")].map((n) =>
        n.classList.contains("relocation-line") ? "move" : "message",
      ),
    );
  assert.equal(order.at(-1), "move");
  await shot("address-move-line");
  assert.equal(await line.locator("button, input, [data-id]").count(), 0);
  await list.getByText("林清").click();
  await page
    .locator(".messages")
    .getByText("已从")
    .waitFor({ state: "detached" });
  await list.getByText("赵凡").click();
  await line.waitFor();
  assert.deepEqual(await line.allTextContents(), [
    "已从 192.0.2.13 换到 192.0.2.22",
  ]);
  assert.ok(
    await page.evaluate(
      () => window.calls.filter((c) => c.cmd === "relocations").length >= 2,
    ),
  );
});

test("换址后改名需核对合并历史和文字草稿，取消不会迁移", async (t) => {
  const { page, click, edit, shot, listMenu } = await screen(t);
  await page.evaluate(() => window.newAddress(true));
  await page.getByLabel("联系人列表").getByText("赵凡").click();
  await edit.fill("只保留在本机的草稿");
  await page.evaluate(() => window.newAddress(false, "赵工"));
  await click("核对合并");
  await shot("address-move");
  await click("取消");
  assert.equal(
    await page.evaluate(() =>
      window.calls.some((c) => c.cmd === "merge_native"),
    ),
    false,
  );
  await click("核对合并");
  await click("确认合并");
  await page
    .locator(".bubble")
    .getByText("旧地址的记录")
    .or(page.locator(".bubble").filter({ hasText: "旧地址的记录" }))
    .first()
    .waitFor();
  await edit
    .getByText("只保留在本机的草稿")
    .or(edit.filter({ hasText: "只保留在本机的草稿" }))
    .first()
    .waitFor();
  const state = await page.evaluate(() => ({
    drafts: Object.keys(localStorage).filter((n) =>
      n.startsWith("utalk.draft.nwt:"),
    ),
    calls: window.calls.filter((c) => c.cmd === "merge_native"),
  }));
  assert.equal(state.calls.length, 1);
  assert.equal(state.calls[0].args.request.last, 120);
  assert.equal(state.drafts.length, 1);
  assert.match(state.drafts[0], /192\.0\.2\.22/);
});

test("原生签名、状态、按需头像和本地备注相互独立", async (t) => {
  const { page, click, shot, listMenu } = await screen(t);
  const list = page.getByLabel("联系人列表");
  const modal = page.getByRole("dialog");
  const profile = {
    status: "meeting",
    signature: "下午三点后可以联系我",
    custom_avatar: true,
  };
  await page.evaluate((info) => window.presence("media", info), profile);
  await list.getByText("开会中").waitFor();
  await list.getByText("李川").click();
  await click("联系人资料");
  await modal.getByText(profile.signature).waitFor();
  await modal.getByText("总部/研发/平台", { exact: true }).waitFor();
  assert.equal(
    await page.evaluate(
      () => window.calls.filter((c) => c.cmd === "native_avatar").length,
    ),
    0,
  );
  await shot("native-profile");
  await page.evaluate(() => (window.avatarError = true));
  await click("查看头像");
  await modal.getByText("重试头像").waitFor();
  await page.evaluate(() => (window.avatarError = false));
  await click("重试头像");
  await modal.getByRole("img", { name: "李川的头像" }).waitFor();
  assert.deepEqual(
    await page.evaluate(
      () => window.calls.find((c) => c.cmd === "native_avatar").args,
    ),
    { addr: "192.0.2.13:2425", device: "a".repeat(32) },
  );
  await page.getByLabel("备注名").fill("李工");
  await page.evaluate(
    (info) => window.presence("media", { ...info, status: "busy" }),
    profile,
  );
  await modal.getByText("忙碌").waitFor();
  assert.equal(await page.getByLabel("备注名").inputValue(), "李工");
  await click("保存");
  await list.getByText("李工").waitFor();
  await page.evaluate(
    (info) =>
      window.presence("media", {
        ...info,
        status: "away",
        signature: "",
        custom_avatar: false,
      }),
    profile,
  );
  await list.getByText("离开").waitFor();
  await page.setViewportSize({ width: 760, height: 510 });
  await click("联系人资料");
  await modal.getByText("离开").waitFor();
  assert.equal(await modal.getByText(profile.signature).count(), 0);
  assert.equal(await modal.getByText("查看头像").count(), 0);
  assert.equal(await page.getByLabel("备注名").inputValue(), "李工");
  assert(await modal.evaluate((el) => el.scrollWidth <= el.clientWidth + 1));
  await shot("native-profile-small");
  await page.keyboard.press("Escape");
  await page.evaluate(() => window.presence("replacement"));
  await list.getByText(/离线 · 192.0.2.13/).waitFor();
  assert.equal(await list.getByText("离开").count(), 0);
});

test("同地址更换设备后保留离线名片，原设备换地址后按设备标识合并", async (t) => {
  const { page, shot, listMenu } = await screen(t);
  const list = page.getByLabel("联系人列表");
  await page.evaluate(() => window.presence("native"));
  await list.getByText("李川").waitFor();
  await list.getByText("李川").click();
  await page.getByLabel("输入消息").waitFor();
  await page.evaluate(() => window.presence("replacement"));
  await list.getByText(/离线 · 192.0.2.13/).waitFor();
  await list.getByText("王丹").waitFor();
  await page.getByText(/设备身份有变/).waitFor();
  assert.equal(await page.getByLabel("输入消息").count(), 0);
  await page.evaluate(() => window.presence("moved"));
  await list.getByText(/仅名片 · 192.0.2.22/).waitFor();
  assert.equal(await list.getByText("李川").count(), 1);
  assert.equal(await list.locator(".person").count(), 4);
  await list.getByText("李川").click();
  await page.setViewportSize({ width: 880, height: 600 });
  await shot("native-small");
  await listMenu();
  await page.getByLabel("按分组筛选").selectOption({ label: "总部/财务" });
  await list.getByText("王丹").waitFor();
  assert.equal(await list.locator(".person").count(), 1);
});

test("部门树逐级折叠、在线筛选和离线时间，原地址备注不重复计数", async (t) => {
  const { page, click, shot, listMenu } = await screen(t);
  const list = page.getByLabel("联系人列表");
  const bar = page.getByLabel("按在线状态筛选");
  await page.evaluate(() => window.presence("ready"));
  const root = list.getByTitle("总部 · 在线 1 人，共 1 人");
  const rd = list.getByTitle("总部/研发 · 在线 1 人，共 1 人");
  await rd.click();
  assert.equal(await list.getByText("李川").count(), 0);
  await root.click();
  await root.click();
  assert.equal(await list.getByText("李川").count(), 0);
  const search = page.getByLabel("搜索联系人或 IP");
  await search.fill("李川");
  await list.getByText("李川").waitFor();
  await search.clear();
  await rd.click();
  await list.getByText("李川").click();
  await click("联系人资料");
  await page.getByLabel("备注名").fill("旧地址备注");
  await click("保存");
  await list.getByText("旧地址备注").waitFor();
  await page.evaluate(() => window.presence("gone"));
  await list.locator(".seen-at").waitFor();
  await click("联系人资料");
  await page
    .getByRole("dialog")
    .getByText(/最近在线/)
    .waitFor();
  await page.keyboard.press("Escape");
  await page.evaluate(() => window.presence("replacement"));
  await list.getByTitle("总部 · 在线 1 人，共 2 人").waitFor();
  await page.setViewportSize({ width: 1080, height: 860 });
  await list.getByText("旧地址备注").scrollIntoViewIfNeeded();
  await shot("tree");
  await listMenu();
  await bar.getByRole("button", { name: /离线/ }).click();
  assert.equal(await list.locator(".person").count(), 1);
  await list.getByText("旧地址备注").waitFor();
  await listMenu();
  await bar.getByRole("button", { name: /在线/ }).click();
  assert.equal(await list.getByText("旧地址备注").count(), 0);
  await listMenu();
  await bar.getByRole("button", { name: /全部/ }).click();
  await page.evaluate(() => window.presence("moved"));
  await list.getByText("李川").waitFor();
  assert.equal(await list.getByText("旧地址备注").count(), 0);
  assert.equal(await list.locator(".person").count(), 4);
  await list.getByTitle("总部 · 在线 2 人，共 2 人").waitFor();
  await page.setViewportSize({ width: 760, height: 510 });
  assert(await list.evaluate((el) => el.scrollWidth <= el.clientWidth + 1));
  await shot("tree-small");
  await click("去 192.0.2.22 发送");
  await page.getByText("已收到内网通名片").waitFor();
});

test("大部门按需展开，搜索仍可直接定位第 2048 人", async (t) => {
  const { page, click, listMenu } = await screen(t);
  await page.evaluate(() => {
    localStorage.setItem(
      "test-roster",
      JSON.stringify(
        Array.from({ length: 2048 }, (_, i) => ({
          key: "row-" + i,
          last_seen: Date.now() - i * 10000,
          peer: {
            addr:
              "192.0." + Math.floor(i / 250) + "." + ((i % 250) + 1) + ":2425",
            client: "内网通",
            user: "",
            host: "",
            charset: "Gbk",
            discovery_only: true,
            nick: "成员" + String(i + 1).padStart(4, "0"),
            group: "总部/服务部/技术支持",
          },
        })),
      ),
    );
  });
  await page.reload({ waitUntil: "networkidle" });
  await click("联系人");
  const list = page.getByLabel("联系人列表");
  await list.getByTitle("总部 · 在线 0 人，共 2048 人").waitFor();
  assert.equal(await list.locator(".person").count(), 60);
  await click("再显示 60 人");
  assert.equal(await list.locator(".person").count(), 120);
  await page.getByLabel("搜索联系人或 IP").fill("成员2048");
  await list.getByText("成员2048").click();
  assert.equal(await list.locator(".person").count(), 1);
  assert.equal(await page.getByLabel("输入消息").count(), 0);
});

test("旧版离线名片和部门仍可查看，仅断开后可确认清除", async (t) => {
  const { page, click, listMenu } = await screen(t);
  await page.evaluate(() => {
    localStorage.setItem(
      "test-roster",
      JSON.stringify([
        {
          key: "192.0.2.22:2425",
          peer: {
            addr: "192.0.2.22:2425",
            client: "内网通",
            user: "",
            host: "",
            nick: "唐宁",
            group: "总部/研发/平台",
            charset: "Gbk",
            discovery_only: true,
          },
        },
      ]),
    );
  });
  await page.reload({ waitUntil: "networkidle" });
  await click("联系人");
  const list = page.getByLabel("联系人列表");
  await list.getByText("唐宁").waitFor();
  await list.getByText(/离线 · 192.0.2.22/).waitFor();
  await list.getByTitle("总部 · 在线 0 人，共 1 人").waitFor();
  await click("设置");
  await click("网络与连接");
  const modal = page.getByRole("dialog");
  await page.setViewportSize({ width: 390, height: 680 });
  await click("高级设置");
  const clear = modal.getByRole("button", { name: "清除本机内网通通讯录" });
  await modal.getByText("本机内网通通讯录 · 1 人").waitFor();
  await modal.getByRole("button", { name: "开始发现" }).click();
  await modal.getByText("断开连接后可清除").waitFor();
  assert.ok(await clear.isDisabled());
  await click("断开连接");
  await clear.click();
  await modal.getByText(/记录、备注和分组保留/).waitFor();
  assert.ok(await modal.evaluate((el) => el.scrollWidth <= el.clientWidth + 1));
  await click("取消");
  const clears = () =>
    page.evaluate(
      () => window.calls.filter((c) => c.cmd === "clear_nwt").length,
    );
  assert.equal(await clears(), 0);
  await clear.click();
  await click("确认清除");
  await modal.getByText(/已清除 1 条/).waitFor();
  assert.equal(await clears(), 1);
  assert.equal(await clear.count(), 0);
  await page.setViewportSize({ width: 1080, height: 720 });
  await page.keyboard.press("Escape");
  await click("联系人");
  assert.equal(await list.getByText("唐宁").count(), 0);
});

test("窄窗口的长部门名不盖住箭头，展开后可换行查看", async (t) => {
  const { page, click, listMenu } = await screen(t);
  await page.evaluate(() => window.presence("native"));
  await page.setViewportSize({ width: 390, height: 600 });
  await click("返回主页");
  await click("联系人");
  await listMenu();
  const filter = page.getByLabel("按分组筛选");
  await filter.waitFor();
  const custom = await filter.evaluate((el) => {
    if (!el.querySelector("selectedcontent")) return false;
    el.options[1].text = "研发部门界面设计组-A".repeat(12);
    el.selectedIndex = 1;
    return true;
  });
  if (!custom) return;
  assert.ok(
    await filter.evaluate((el) => {
      const label = el.querySelector("selectedcontent");
      return (
        label.scrollWidth > label.clientWidth &&
        getComputedStyle(label).textOverflow === "ellipsis" &&
        el.scrollWidth <= el.clientWidth + 1
      );
    }),
  );
  await filter.click();
  const option = filter.locator("option").nth(1);
  await option.waitFor();
  assert.ok(
    await option.evaluate((el) => {
      const rect = el.getBoundingClientRect();
      return (
        rect.left >= 0 &&
        rect.right <= innerWidth &&
        rect.height > 40 &&
        el.scrollWidth <= el.clientWidth + 1
      );
    }),
  );
});

test("联系人标签直接进入会话并获得光标，头像打开资料卡", async (t) => {
  const { page, click, edit } = await screen(t);
  await click("联系人");
  await page.getByLabel("联系人列表").getByText("陈松").click();
  await edit.waitFor();
  await page.waitForFunction(() =>
    document.activeElement?.classList.contains("ProseMirror"),
  );
  await page.getByRole("button", { name: "联系人资料" }).click();
  const dialog = page.getByRole("dialog");
  await dialog.getByText("192.0.2.12", { exact: false }).waitFor();
  await dialog.getByRole("button", { name: "保存", exact: true }).waitFor();
  await page.keyboard.press("Escape");
  await dialog.waitFor({ state: "hidden" });
});

test("点击会话列表进入聊天时光标直接落在输入框", async (t) => {
  const { page, click } = await screen(t);
  // 林清 writes first, so the recent tab lists the chat.
  await page.evaluate(() => window.receiveText("在吗"));
  await click("会话");
  await page.locator(".searchbox input").focus();
  await page.getByLabel("最近会话").getByText("林清").click();
  await page.waitForFunction(() =>
    document.activeElement?.classList.contains("ProseMirror"),
  );
});

test("刚进入会话就打开右键菜单，输入框不抢回光标关掉菜单", async (t) => {
  const { page, click, menu, entry } = await screen(t);
  await click("联系人");
  await page.getByLabel("联系人列表").getByText("陈松").click();
  await page.locator('.line[data-id="6"]').waitFor();
  await menu(6);
  const item = page.getByRole("menuitem", { name: "复制", exact: true });
  await item.waitFor();
  // WebKit moves focus to <body> while a menu item is pressed.
  await page.evaluate(() => document.activeElement?.blur());
  await page.waitForTimeout(400);
  assert.equal(await item.count(), 1);
  await entry("复制");
  await page.waitForFunction(() => window.copied === "收到");
});

test("资料窗打开时内网通联系人改签名，立即显示新签名", async (t) => {
  const { page, click } = await screen(t);
  const modal = page.getByRole("dialog");
  const info = { status: null, signature: "旧签名", custom_avatar: false };
  await page.evaluate((i) => window.presence("chat", i), info);
  await page.getByLabel("联系人列表").getByText("李川").click();
  await click("联系人资料");
  await modal.getByText("旧签名").waitFor();
  // X_CHANGE_SIGN (1002) arrives as a card update with only SIGN changed.
  await page.evaluate(
    (i) => window.presence("chat", { ...i, signature: "新签名" }),
    info,
  );
  await modal.getByText("新签名").waitFor();
  assert.equal(await modal.getByText("旧签名").count(), 0);
});
