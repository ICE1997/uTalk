import test from "node:test";
import assert from "node:assert/strict";
import { screen } from "../support/screen.mjs";
import { savedNetworkPrefs } from "../support/actions.mjs";

test("网络设置统一入口，窄屏可返回设置，欢迎页断线后可重试", async (t) => {
  const { page, click, shot, listMenu } = await screen(t);
  await page.reload({ waitUntil: "networkidle" });
  const welcome = page.locator(".welcome");
  await welcome.getByText("连接局域网").waitFor();
  const nav = page.getByRole("navigation", { name: "主菜单" });
  assert.equal(
    await nav.getByRole("button", { name: /连接日志|网络与连接/ }).count(),
    0,
  );
  assert.doesNotMatch(await welcome.innerText(), /IPMsg|UDP|开始内网聊天/);
  await shot("welcome-clean");
  await click("开始发现");
  await welcome.getByText("已连接", { exact: true }).waitFor();
  await page.setViewportSize({ width: 390, height: 680 });
  await page.evaluate(() => window.loseNetwork());
  await welcome.getByText("网卡不可用").waitFor();
  await click("立即重试");
  // Back online, a narrow window shows the list again.
  await page.locator(".self-card").getByText("在线", { exact: true }).waitFor();
  await click("设置");
  await click("网络与连接");
  const dialog = page.getByRole("dialog");
  const content = dialog.locator(".preferences-content");
  const broadcast = dialog.getByRole("switch", { name: "广播发现" });
  const startup = dialog.getByRole("switch", { name: "启动后自动上线" });
  await broadcast.waitFor();
  assert.ok(await broadcast.isChecked());
  assert.equal(
    await dialog.getByRole("group", { name: "网络选项" }).count(),
    0,
  );
  assert.equal(
    await dialog.getByRole("button", { name: "连接方式" }).count(),
    0,
  );
  assert.doesNotMatch(await content.innerText(), /127\.0\.0\.1:2425/);
  for (const name of ["定向地址", "高级设置", "网络诊断"])
    await dialog.getByRole("button", { name, exact: true }).waitFor();
  await startup.click();
  await dialog.getByText("已保存", { exact: true }).waitFor();
  assert.ok(await startup.isChecked());
  assert.equal((await savedNetworkPrefs(page)).autoConnect, true);
  assert(await dialog.evaluate((el) => el.scrollWidth <= el.clientWidth + 1));
  await shot("network-settings-small");
  // Short enough that the opened log scrolls the page.
  await page.setViewportSize({ width: 390, height: 520 });
  await click("网络诊断");
  const log = dialog.getByText(/已发送上线通知/);
  assert.ok(!(await log.isVisible()));
  await dialog.getByText("连接日志", { exact: true }).click();
  await log.waitFor();
  assert.ok(
    await content.evaluate((el) => {
      el.scrollTo({ top: el.scrollHeight, behavior: "instant" });
      return el.scrollTop > 0;
    }),
  );
  await click("返回网络与连接");
  await broadcast.waitFor();
  assert.equal(await content.evaluate((el) => el.scrollTop), 0);
  assert.ok(await startup.isChecked());
  await click("返回设置");
  await dialog.getByLabel("显示昵称").waitFor();
});

test("定向地址批量校验、重叠网卡和跨网段提示", async (t) => {
  const { page, click, shot, listMenu } = await screen(t);
  await click("设置");
  await click("网络与连接");
  await click("定向地址");
  const input = page.getByLabel("通过 IP 添加联系人");
  await input.fill("192.0.2.13,192.0.2.13");
  await click("添加");
  await page.getByText("输入中有重复地址").waitFor();
  await input.fill("192.0.2.13 192.0.2.0/24");
  await click("添加");
  await page.getByText("IPv4 地址无效").waitFor();
  assert.equal(
    await page.evaluate(
      () => window.calls.filter((c) => c.cmd === "configure_network").length,
    ),
    0,
  );
  await input.evaluate((el) => {
    const clipboardData = new DataTransfer();
    clipboardData.setData("text/plain", "192.0.2.13\n192.0.2.97，198.51.100.4");
    el.select();
    el.dispatchEvent(
      new ClipboardEvent("paste", {
        clipboardData,
        bubbles: true,
        cancelable: true,
      }),
    );
  });
  await click("添加");
  await page.getByText("经 VPN /26").waitFor();
  await page.getByText("同网段 以太网 /24").waitFor();
  await page.getByText("跨网段，请确认双向可达").waitFor();
  await shot("addresses");
});

test("添加联系人直达定向地址，返回保留未提交 IP，网络设置无导入入口", async (t) => {
  const { page, click, listMenu } = await screen(t);
  const modal = page.getByRole("dialog");
  await listMenu();
  await click("添加联系人");
  const input = modal.getByLabel("通过 IP 添加联系人");
  await input.fill("192.0.2.97");
  async function noImport() {
    assert.equal(
      await modal.locator('input[type="file"], textarea').count(),
      0,
    );
    assert.doesNotMatch(await modal.innerText(), /导入|选择文件/);
  }
  await noImport();
  await click("返回网络与连接");
  await modal.getByRole("switch", { name: "广播发现" }).waitFor();
  await noImport();
  await click("定向地址");
  assert.equal(await input.inputValue(), "192.0.2.97");
  assert.equal(
    await page.evaluate(() =>
      window.calls.some((c) => c.cmd === "configure_network"),
    ),
    false,
  );
  await click("返回网络与连接");
  await click("高级设置");
  await modal.getByLabel("通信网卡").waitFor();
  await noImport();
  await modal.getByText("本机内网通通讯录 · 1 人").waitFor();
  assert.ok(await modal.getByLabel("清除本机内网通通讯录").isDisabled());
  await page.keyboard.press("Escape");
  await page.evaluate(() => window.presence("device"));
  await page
    .getByLabel("联系人列表")
    .getByText("192.0.2.13", { exact: true })
    .click();
  await page.getByText(/已发现内网通设备/).waitFor();
});

test("原生诊断显示能力与重试，导出请求不带本机日志或联系人", async (t) => {
  const { page, click, shot, listMenu } = await screen(t);
  await click("设置");
  await click("网络与连接");
  await click("网络诊断");
  const modal = page.getByRole("dialog");
  const diagnostic = modal.getByLabel("内网通原生诊断");
  await diagnostic.getByText("已连接，支持图片和文件").waitFor();
  // Healthy: no port row, no counters.
  assert.equal(await diagnostic.locator(".diagnostic-ports, dl").count(), 0);
  assert.equal(
    await diagnostic.getByRole("button", { name: "开始记录命令号" }).count(),
    0,
  );
  await click("原生命令记录");
  await click("开始记录命令号");
  await diagnostic.getByText("接收 · 9876 · 未识别").waitFor();
  await click("停止并清空");
  await diagnostic
    .getByLabel("原生命令", { exact: true })
    .waitFor({ state: "detached" });
  // The summary names the latest problem, not the newer routine event.
  const events = diagnostic.locator("details.diagnostic-events");
  await events.locator("summary").getByText("原生会话断开").waitFor();
  await events.locator("summary").click();
  await events.getByRole("list").getByText("原生会话已恢复").waitFor();
  await shot("diagnostics");
  await page.evaluate(() => (window.cancelSave = true));
  await click("导出脱敏报告");
  await page.waitForFunction(() =>
    window.calls.some((c) => c.cmd === "export_diagnostics"),
  );
  assert.equal(await diagnostic.getByText("脱敏报告已保存").count(), 0);
  await page.evaluate(() => (window.cancelSave = false));
  await click("导出脱敏报告");
  await diagnostic.getByText("脱敏报告已保存").waitFor();
  const args = await page.evaluate(() =>
    window.calls
      .filter((c) => c.cmd === "export_diagnostics")
      .map((c) => c.args),
  );
  assert.deepEqual(args, [{}, {}]);
  await page.evaluate(() => (window.portBusy = true));
  await click("返回网络与连接");
  await click("定向地址");
  await click("返回网络与连接");
  await click("网络诊断");
  await diagnostic.getByText(/约 8 秒后重试/).waitFor();
  await diagnostic.getByText("UDP 9012 未启用").waitFor();
  await page.setViewportSize({ width: 760, height: 510 });
  assert(await modal.evaluate((el) => el.scrollWidth <= el.clientWidth + 1));
  await shot("diagnostics-retry");
  await page.evaluate(() => (window.portBusy = false));
  await diagnostic
    .getByText("已连接，支持图片和文件")
    .waitFor({ timeout: 7000 });
});

test("启动后自动发现局域网，不停在连接页", async (t) => {
  const { page, listMenu } = await screen(t);
  await page.evaluate(() => localStorage.setItem("test-autostart", "yes"));
  await page.reload({ waitUntil: "networkidle" });
  await page.locator(".welcome").getByText("已连接", { exact: true }).waitFor();
  assert.equal(
    await page.getByRole("button", { name: "开始发现", exact: true }).count(),
    0,
  );
});

test("本机端口被占用时提示，恢复后自动收起，不收走其他提示", async (t) => {
  const { page } = await screen(t);
  const alert = page.getByRole("alert");
  const taken = "UDP 9011 已被占用，可能是本机的内网通在运行，退出它后自动恢复";
  await page.evaluate(
    (detail) => window.notice({ type: "warning", detail }),
    taken,
  );
  await alert.getByText(taken).waitFor();
  await page.evaluate(
    (detail) => window.notice({ type: "resolved", detail }),
    taken,
  );
  await alert.waitFor({ state: "detached" });
  // A later, different warning stays when an older one is resolved.
  await page.evaluate(() =>
    window.notice({ type: "warning", detail: "签名校验失败" }),
  );
  await page.evaluate(
    (detail) => window.notice({ type: "resolved", detail }),
    taken,
  );
  await alert.getByText("签名校验失败").waitFor();
  assert.equal(await alert.count(), 1);
});

test("扫描其他网段：显示进度，可停止，找到的网段可添加和移除", async (t) => {
  const { page, click, shot } = await screen(t);
  await click("设置");
  await click("网络与连接");
  await click("定向地址");
  const range = page.getByLabel("扫描范围");
  // The test adapter is not private, so there is no suggestion.
  assert.equal(await range.inputValue(), "");
  await range.fill("198.51.100.0/23");
  await click("扫描");
  await page.getByText("正在扫描 240/508").waitFor();
  assert.ok(await range.isDisabled());
  await page.evaluate(() => {
    window.scanFound = [
      { subnet: "198.51.100.0", hosts: ["198.51.100.7", "198.51.100.9"] },
      { subnet: "198.51.101.0", hosts: ["198.51.101.20"] },
    ];
    window.finishScan();
  });
  await page.getByText("找到 2 个网段").waitFor();
  assert.equal(await page.evaluate(() => window.scanRange), "198.51.100.0/23");
  const row = page.locator(".network-scan .address-row", {
    hasText: "198.51.100.0/24",
  });
  await row.getByText("2 台").waitFor();
  await shot("network-scan");
  await row.getByRole("button", { name: "添加", exact: true }).click();
  await page.getByText("已添加定向网段").waitFor();
  await row.getByRole("button", { name: "已添加" }).waitFor();
  assert.deepEqual(
    await page.evaluate(
      () =>
        window.calls.findLast((c) => c.cmd === "configure_network").args.prefs
          .subnets,
    ),
    ["198.51.100.0"],
  );
  await page.getByText("定向网段 · 1/8").waitFor();
  await page.getByText("暂无在线").waitFor();
  await click("移除 198.51.100.0/24");
  await page.getByText("定向网段 · 0/8").waitFor();
  await click("扫描");
  await page.getByText("正在扫描 240/508").waitFor();
  // Leaving the page keeps the scan in view and stoppable.
  await click("桌面与文件");
  await click("网络与连接");
  await click("定向地址");
  await page.getByText("正在扫描 240/508").waitFor();
  await page.evaluate(() => (window.scanFound = []));
  await click("停止");
  await page.getByText("没有找到其他网段的内网通").waitFor();
});
