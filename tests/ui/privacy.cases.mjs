import test from "node:test";
import assert from "node:assert/strict";
import { screen } from "../support/screen.mjs";

test("设备指纹验证、明文提示与身份变化拦截", async (t) => {
  const { page, click, shot, edit } = await screen(t);
  await click("设备安全 · 加密 · 未验证");
  await shot("device");
  const code = page.getByPlaceholder("末 8 位");
  await code.fill("00000000");
  await click("确认验证");
  await page.getByText(/末 8 位不匹配/).waitFor();
  await code.fill("91ec832a");
  await click("确认验证");
  await page.getByText("加密 · 已验证", { exact: true }).last().waitFor();
  await page.keyboard.press("Escape");
  await page.getByText("陈松", { exact: true }).first().click();
  // Plaintext is the norm: no header badge; the card opens from the menu.
  assert.equal(await page.getByLabel(/^设备安全 · /).count(), 0);
  await click("会话设置");
  await page.getByRole("menuitem", { name: "设备与安全" }).click();
  await page.getByText(/旧版协议/).waitFor();
  await page.keyboard.press("Escape");
  await page.getByText("林清", { exact: true }).first().click();
  await page.evaluate(() => window.replaceDevice());
  await page.getByText(/核对指纹后才能收发/).waitFor();
  assert.equal(await edit.count(), 0);
  await shot("changed");
});

test("黑名单、保留期限、锁定解锁及备份确认", async (t) => {
  const { page, click, shot, edit } = await screen(t);
  await click("设备安全 · 加密 · 未验证");
  await click("拉黑设备");
  await click("确认拉黑");
  await click("设置");
  await click("安全与隐私");
  await shot("security");
  await click("解除拉黑");
  await click("确认解除拉黑");
  await page.getByText(/在聊天标题下的加密状态中核对指纹/).waitFor();
  await click("备份");
  assert.ok(await page.getByRole("button", { name: "创建备份" }).isDisabled());
  await click("隐私");
  await page.getByLabel("自动锁定").selectOption("1");
  await page.getByLabel("新 PIN").fill("123456");
  await page.getByLabel("重复 PIN").fill("123456");
  // Retention applies on its own, once a shorter one is acknowledged, and
  // leaves the unsaved lock change for its own button.
  const saved = () =>
    page.evaluate(() => window.__TAURI_INTERNALS__.invoke("security_info"));
  await page.getByLabel("聊天记录保留").selectOption("30");
  assert.equal((await saved()).days, 0);
  // Ticking it applies the change and removes it, so click, not check().
  await page.getByLabel(/我了解/).click();
  await page.waitForFunction(async () => {
    const info = await window.__TAURI_INTERNALS__.invoke("security_info");
    return info.days === 30;
  });
  assert.equal((await saved()).minutes, 0);
  assert.equal(await page.getByLabel(/我了解/).count(), 0);
  await click("保存");
  await page.getByText("已保存", { exact: true }).waitFor();
  assert.equal(await page.getByText("本地数据库仍为明文").count(), 0);
  await shot("privacy");
  await click("立即锁定");
  await page.getByRole("heading", { name: "输入 PIN" }).waitFor();
  assert.equal(await edit.count(), 0);
  await shot("locked");
  await page.getByLabel("应用 PIN").fill("567890");
  await click("解锁");
  await page.getByText("PIN 不正确，请稍后重试", { exact: true }).waitFor();
  // Like the desktop vault, a wrong PIN blocks retries for two seconds.
  await page.getByLabel("应用 PIN").fill("123456");
  await click("解锁");
  await page.getByText("请稍后重试", { exact: true }).waitFor();
  await page.waitForTimeout(2100);
  await page.getByLabel("应用 PIN").fill("123456");
  await click("解锁");
  await edit.waitFor();
  await click("设置");
  await click("断开后修改");
  await page
    .getByRole("textbox", { name: "显示昵称", disabled: false })
    .waitFor();
  await click("安全与隐私");
  await click("备份");
  await page.getByText(/备份聊天记录和设置/).waitFor();
  await click("恢复备份");
  await page.getByText(/1\.7\.0 前的备份会清空置顶、提醒和待办/).waitFor();
  await click("取消");
  assert.equal(
    await page.evaluate(
      () => window.calls.filter((c) => c.cmd === "history_archive").length,
    ),
    0,
  );
});

test("还原后刷新个人标记，已到期的提醒只在列表显示", async (t) => {
  const { page, click } = await screen(t);
  await click("设置");
  await click("断开后修改");
  await page
    .getByRole("textbox", { name: "显示昵称", disabled: false })
    .waitFor();
  await click("安全与隐私");
  await click("备份");
  await page.evaluate(() => {
    const bridge = window.__TAURI_INTERNALS__;
    const invoke = bridge.invoke;
    let restored = false;
    bridge.invoke = async (cmd, args) => {
      if (cmd === "history_archive" && args.restore) {
        restored = true;
        return "D:/before.utbackup";
      }
      if (restored && cmd === "message_marks") {
        return [
          {
            key: "a",
            id: 1,
            due: 1,
            pinned: true,
            notified: true,
            excerpt: "还原的提醒",
          },
        ];
      }
      return invoke(cmd, args);
    };
  });
  await click("恢复备份");
  await click("选择备份");
  await page.getByText(/恢复完成.*before.utbackup/).waitFor();
  await page.keyboard.press("Escape");
  await page
    .locator('[aria-label="消息提醒"] .nav-count')
    .filter({ hasText: "1" })
    .waitFor();
  assert.equal(await page.locator(".due-toast").count(), 0);
  await click("消息提醒");
  await page.getByText("还原的提醒").waitFor();
});

test("备份、保护副本和恢复进度分开显示，失败后可重新操作", async (t) => {
  const { page, click } = await screen(t);
  await click("设置");
  await click("断开后修改");
  await page
    .getByRole("textbox", { name: "显示昵称", disabled: false })
    .waitFor();
  await click("安全与隐私");
  await click("备份");
  await page.evaluate(() => {
    const bridge = window.__TAURI_INTERNALS__;
    const invoke = bridge.invoke;
    bridge.invoke = async (cmd, args) => {
      if (
        cmd === "plugin:event|listen" &&
        args.event === "utalk-archive-progress"
      )
        window.progress = (stage, percent) =>
          args.handler({ payload: { stage, percent } });
      if (cmd === "history_archive") {
        window.progress(args.restore ? "safety" : "backup", 40);
        return new Promise((resolve, reject) => {
          window.endArchive = () =>
            args.restore
              ? reject("聊天记录所在磁盘空间不足")
              : resolve("D:/saved.utbackup");
        });
      }
      return invoke(cmd, args);
    };
  });
  const create = page.getByRole("button", { name: "创建备份" });
  await create.click();
  await page.getByRole("progressbar", { name: "正在备份" }).waitFor();
  assert.ok(await create.isDisabled());
  await page.evaluate(() => window.endArchive());
  await page.getByText(/备份已保存至.*saved.utbackup/).waitFor();
  assert.equal(await page.getByRole("progressbar").count(), 0);
  await click("恢复备份");
  await click("选择备份");
  await page.getByRole("progressbar", { name: "正在另存当前数据" }).waitFor();
  await page.evaluate(() => window.progress("restore", 65));
  const bar = page.getByRole("progressbar", { name: "正在恢复" });
  await bar.waitFor();
  assert.equal(await bar.getAttribute("value"), "65");
  await page.evaluate(() => window.endArchive());
  await page.getByText(/磁盘空间不足/).waitFor();
  assert.equal(await page.getByRole("progressbar").count(), 0);
  assert.ok(await create.isEnabled());
});

test("小窗口设备指纹和隐私设置不溢出", async (t) => {
  const { page, click, shot } = await screen(t);
  await page.setViewportSize({ width: 390, height: 680 });
  await click("设备安全 · 加密 · 未验证");
  const dialog = page.getByRole("dialog");
  await dialog.waitFor();
  await shot("small-device");
  assert.ok(
    await dialog.evaluate((el) => el.scrollWidth <= el.clientWidth + 1),
  );
  await page.keyboard.press("Escape");
  await click("返回主页");
  await click("设置");
  await click("安全与隐私");
  await click("隐私");
  await shot("small-privacy");
  assert.ok(
    await dialog.evaluate((el) => el.scrollWidth <= el.clientWidth + 1),
  );
});
