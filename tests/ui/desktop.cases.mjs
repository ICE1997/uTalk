import test from "node:test";
import assert from "node:assert/strict";
import { screen } from "../support/screen.mjs";

const lastCall = (page, cmd) =>
  page.evaluate(
    (cmd) => window.calls.findLast((c) => c.cmd === cmd)?.args,
    cmd,
  );

test("桌面偏好开关写入桌面端，保存失败时保持原值", async (t) => {
  const { page, click } = await screen(t);
  await click("设置");
  await click("桌面与文件");
  const notify = page.getByRole("switch", { name: "新消息通知" });
  const tray = page.getByRole("switch", { name: /关闭窗口时最小化到/ });
  const autostart = page.getByRole("switch", { name: "开机自启动" });
  const toggled = (name, checked) =>
    page.getByRole("switch", { name, checked, disabled: false }).waitFor();
  await toggled("新消息通知", true);
  await notify.click();
  await toggled("新消息通知", false);
  assert.deepEqual(await lastCall(page, "set_desktop_setting"), {
    setting: "notifications",
    enabled: false,
  });
  await autostart.click();
  await toggled("开机自启动", true);
  assert.deepEqual(await lastCall(page, "set_desktop_setting"), {
    setting: "autostart",
    enabled: true,
  });
  await page.evaluate(() => (window.failDesktopSetting = "无法写入配置"));
  await tray.click();
  await page.getByText(/保存桌面设置失败。无法写入配置/).waitFor();
  assert.equal(await tray.getAttribute("aria-checked"), "true");
  // Settings reopen with what the desktop side saved.
  await page.keyboard.press("Escape");
  await click("设置");
  await click("桌面与文件");
  await toggled("开机自启动", true);
  assert.equal(await notify.getAttribute("aria-checked"), "false");
});

test("清理过期记录只删除保留期之前的消息", async (t) => {
  const { page, click } = await screen(t);
  await page.evaluate(() => window.ageMessage("b", 5, 30));
  await click("设置");
  await click("断开后修改");
  await page
    .getByRole("textbox", { name: "显示昵称", disabled: false })
    .waitFor();
  await click("安全与隐私");
  await click("隐私");
  await page.getByLabel("聊天记录保留").selectOption("7");
  assert.equal(
    await page.getByRole("button", { name: "保存", exact: true }).count(),
    0,
  );
  // Ticking it applies the change and removes it, so click, not check().
  await page.getByLabel(/我了解/).click();
  await page.getByLabel(/我了解/).waitFor({ state: "detached" });
  await click("备份");
  await page.getByText("保留最近 7 天，不删磁盘文件").waitFor();
  await click("立即清理");
  await click("确认清理");
  await page.getByText("已清理 1 条过期记录").waitFor();
  await click("立即清理");
  await click("确认清理");
  await page.getByText("已清理 0 条过期记录").waitFor();
});

test("更改应用锁需要当前 PIN，未启用自动锁定时不会锁屏", async (t) => {
  const { page, click, edit } = await screen(t);
  const locked = () =>
    page.evaluate(() =>
      window.__TAURI_INTERNALS__.invoke("lock_status", {
        active: false,
        lock: true,
      }),
    );
  assert.equal(await locked(), false);
  await click("设置");
  await click("安全与隐私");
  await click("隐私");
  await page.getByLabel("自动锁定").selectOption("5");
  await page.getByLabel("新 PIN").fill("123456");
  await page.getByLabel("重复 PIN").fill("123456");
  await click("保存");
  await page.getByText("已保存", { exact: true }).waitFor();
  // The hidden PIN field keeps focus when the lock page is clicked.
  await click("立即锁定");
  const field = page.getByLabel("应用 PIN");
  await field.waitFor();
  await page.getByRole("heading", { name: "输入 PIN" }).click();
  await page.mouse.click(8, 8);
  assert.ok(await field.evaluate((el) => el === document.activeElement));
  await page.keyboard.type("123456");
  await page.keyboard.press("Enter");
  await edit.waitFor();
  await click("设置");
  await click("安全与隐私");
  await click("隐私");
  await page.getByLabel("自动锁定").selectOption("15");
  await page.getByLabel("当前 PIN").fill("654321");
  await click("保存");
  await page.getByText(/PIN 不正确/).waitFor();
  const info = await page.evaluate(() =>
    window.__TAURI_INTERNALS__.invoke("security_info"),
  );
  assert.equal(info.minutes, 5);
  // Commands reject with the desktop's CommandError shape.
  const refused = await page.evaluate(() =>
    window.__TAURI_INTERNALS__
      .invoke("set_privacy", {
        minutes: 2,
        days: 0,
        previews: false,
        current: "123456",
        pin: "",
      })
      .then(
        () => null,
        (e) => e,
      ),
  );
  assert.deepEqual(refused, { code: "invalid", message: "无效的隐私选项" });
});

for (const platform of ["windows", "mac"]) {
  test("按 " + platform + " 平台显示窗口按钮、快捷键和托盘文案", async (t) => {
    const { page, click } = await screen(t, 1, { platform });
    const windows = platform === "windows";
    const titlebar = page.locator(".titlebar");
    assert.equal(await titlebar.count(), windows ? 1 : 0);
    if (windows) {
      const icon = titlebar.locator(".titlebar-name img");
      await icon.waitFor();
      assert.ok(
        await icon.evaluate((img) => img.complete && img.naturalWidth > 0),
        "the title bar shows the app icon",
      );
    }
    if (windows)
      for (const name of ["最小化", "最大化", "关闭窗口"])
        await titlebar.getByRole("button", { name }).waitFor();
    assert.equal(
      await page.getByRole("button", { name: "全局搜索" }).textContent(),
      windows ? "CtrlK" : "⌘K",
    );
    await click("设置");
    await click("桌面与文件");
    await page
      .getByRole("switch", {
        name: "关闭窗口时最小化到" + (windows ? "托盘" : "菜单栏"),
      })
      .waitFor();
    await click("安全与隐私");
    await click("备份");
    await page.getByText(windows ? /Windows 账户/ : /macOS 账户/).waitFor();
  });
}

test("检查更新：离线时说明原因，有新版本时设置页和主界面都可更新", async (t) => {
  const { page, click, shot } = await screen(t);
  await click("设置");
  await click("桌面与文件");
  const auto = page.getByRole("switch", { name: "自动检查更新" });
  assert.equal(await auto.getAttribute("aria-checked"), "true");
  await page.evaluate(() => (window.updateOffline = true));
  await click("检查更新");
  await page.getByText(/检查更新失败/).waitFor();
  await page.evaluate(() => {
    window.updateOffline = false;
    window.updateVersion = null;
  });
  await click("检查更新");
  await page.getByText("已是最新").waitFor();
  await page.getByText("uTalk 1.9.2").waitFor();
  await page.evaluate(() => (window.updateVersion = "1.9.3"));
  await click("检查更新");
  await page.getByText("可更新到 1.9.3").waitFor();
  await shot("update-settings");
  await click("返回会话");
  const banner = page.locator(".update-banner");
  await banner.getByText("uTalk 1.9.3 可更新").waitFor();
  await shot("update-banner");
  await banner.getByRole("button", { name: "更新", exact: true }).click();
  await banner.getByText(/正在下载 uTalk 1\.9\.3… 99%/).waitFor();
  assert.ok(await page.evaluate(() => window.updateInstalled));
});

test("检查更新：Windows 便携版只打开下载页，不运行安装程序", async (t) => {
  const { page, click } = await screen(t);
  await page.evaluate(() => {
    window.portable = true;
    window.updateVersion = "1.9.3";
  });
  await click("设置");
  await click("桌面与文件");
  await click("检查更新");
  await page.getByText("可更新到 1.9.3").waitFor();
  await click("返回会话");
  const banner = page.locator(".update-banner");
  await banner.getByRole("button", { name: "下载", exact: true }).click();
  await page.waitForFunction(() => window.releasesOpened);
  assert.equal(await banner.getByText(/正在下载/).count(), 0);
  await banner.getByRole("button", { name: "下载", exact: true }).waitFor();
});
