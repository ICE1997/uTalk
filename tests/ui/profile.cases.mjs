import test from "node:test";
import assert from "node:assert/strict";
import { screen } from "../support/screen.mjs";
import { savedNetworkPrefs } from "../support/actions.mjs";

test("个人资料在线一次保存头像、签名、状态和部门，切换分类保持资料与连接", async (t) => {
  const { page, click, shot } = await screen(t);
  const modal = page.getByRole("dialog");
  await click("设置");
  const nick = modal.getByLabel("显示昵称");
  const department = modal.getByLabel("我的部门");
  const signature = modal.getByLabel("个性签名");
  const status = modal.getByLabel("我的在线状态");
  const avatarInput = modal.getByLabel("更换头像");
  const save = modal.getByRole("button", { name: "保存", exact: true });
  const saved = modal.getByText("资料已保存", { exact: true });
  await department.waitFor();
  await signature.waitFor();
  assert.equal(await save.count(), 1);
  assert.equal(
    await modal.getByRole("button", { name: "保存名片" }).count(),
    0,
  );
  assert.ok(await nick.isDisabled());
  const png = await page.evaluate(() => {
    const c = document.createElement("canvas");
    c.width = 256;
    c.height = 164;
    const context = c.getContext("2d");
    context.fillStyle = "#0b766e";
    context.fillRect(0, 0, c.width, c.height);
    context.fillStyle = "white";
    context.font = "bold 80px sans-serif";
    context.fillText("林", 88, 112);
    return c.toDataURL().split(",")[1];
  });
  await avatarInput.setInputFiles({
    name: "card.png",
    mimeType: "image/png",
    buffer: Buffer.from(png, "base64"),
  });
  const avatar = modal.getByAltText("我的头像");
  await avatar.waitFor();
  await avatar.evaluate((img) => img.decode());
  assert.deepEqual(
    await avatar.evaluate((img) => [img.naturalWidth, img.naturalHeight]),
    [160, 160],
  );
  const preview = await avatar.getAttribute("src");
  await signature.fill("正在测试名片");
  await status.click();
  await page.getByRole("menuitemradio", { name: "开会中" }).click();
  await department.fill("总部 / 研发 / 平台");
  const writes = () =>
    page.evaluate(() =>
      window.calls
        .filter(
          (c) =>
            c.cmd === "configure_network" ||
            (c.cmd === "own_card" && c.args.card),
        )
        .map((c) => c.cmd)
        .sort(),
    );
  assert.deepEqual(await writes(), []);
  await save.click();
  await saved.waitFor();
  assert.deepEqual(await writes(), ["configure_network", "own_card"]);
  assert.deepEqual(await page.evaluate(() => window.ownCard), {
    signature: "正在测试名片",
    status: 2,
    avatar: preview.split(",")[1],
  });
  assert.equal(await department.inputValue(), "总部/研发/平台");
  assert.ok(await nick.isDisabled());
  await page.locator(".self-avatar img").waitFor();
  await shot("native-card");
  await click("网络与连接");
  await click("网络诊断");
  await modal
    .getByText(/127\.0\.0\.1:2425/)
    .first()
    .waitFor();
  await click("返回网络与连接");
  await click("高级设置");
  const off = modal.getByRole("radio", { name: "关闭内网通", exact: true });
  assert.ok(await off.isDisabled());
  for (const field of [department, signature, status, avatarInput]) {
    assert.equal(await field.count(), 0);
  }
  assert.equal(await modal.getByText("我的内网通名片").count(), 0);
  await click("个人资料");
  await avatar.waitFor();
  assert.equal(await avatar.getAttribute("src"), preview);
  assert.equal(await department.inputValue(), "总部/研发/平台");
  assert.equal(await signature.inputValue(), "正在测试名片");
  assert.equal(await status.getAttribute("data-value"), "2");
  assert.ok(await nick.isDisabled());
  await click("移除头像");
  assert.equal(await avatar.count(), 0);
  assert.equal(await saved.count(), 0);
  await page.locator(".self-avatar img").waitFor();
  await save.click();
  await saved.waitFor();
  assert.equal(await page.evaluate(() => window.ownCard.avatar), null);
  assert.equal(await page.locator(".self-avatar img").count(), 0);
  await click("网络与连接");
  await click("高级设置");
  assert.ok(await off.isDisabled());
  await modal.getByRole("button", { name: "断开连接" }).click();
  await off.click();
  await modal.getByText("已保存", { exact: true }).waitFor();
  assert.ok(await off.isChecked());
  const prefs = await savedNetworkPrefs(page);
  assert.equal(prefs.nwt, false);
  assert.equal(prefs.nativeOnly, false);
  assert.equal(prefs.department, "总部/研发/平台");
  assert.equal(prefs.broadcast, true);
  await shot("network");
  await modal.getByRole("radio", { name: "兼容模式", exact: true }).click();
  await modal.getByText("已保存", { exact: true }).waitFor();
  assert.deepEqual(await savedNetworkPrefs(page), {
    ...prefs,
    nwt: true,
    nativeOnly: false,
  });
});

test("个人资料只重试未保存的字段，切换分类保留输入和最新网络选项", async (t) => {
  const { page, click } = await screen(t);
  const modal = page.getByRole("dialog");
  const department = modal.getByLabel("我的部门");
  const signature = modal.getByLabel("个性签名");
  const configs = () =>
    page.evaluate(() =>
      window.calls
        .filter((c) => c.cmd === "configure_network")
        .map((c) => c.args.prefs),
    );
  await click("设置");
  await department.fill("总部 / 测试");
  await signature.fill("下午开会");
  await click("网络与连接");
  await modal.getByRole("switch", { name: "广播发现" }).click();
  await modal.getByText("已保存", { exact: true }).waitFor();
  await click("个人资料");
  assert.equal(await department.inputValue(), "总部 / 测试");
  assert.equal(await signature.inputValue(), "下午开会");
  await page.evaluate(() => {
    window.cardSaveError = "名片保存失败";
  });
  await click("保存");
  await modal
    .getByRole("alert")
    .filter({ hasText: "部门已保存。名片保存失败" })
    .waitFor();
  assert.equal(await signature.inputValue(), "下午开会");
  assert.deepEqual(
    (await configs()).map((p) => [p.department, p.broadcast]),
    [
      ["", false],
      ["总部/测试", false],
    ],
  );
  await page.evaluate(() => {
    window.cardSaveError = "";
  });
  await click("保存");
  await modal.getByText("资料已保存", { exact: true }).waitFor();
  assert.equal((await configs()).length, 2);
  assert.equal(await department.inputValue(), "总部/测试");
  assert.equal(await page.evaluate(() => window.ownCard.signature), "下午开会");
  assert.ok(
    await modal.getByRole("button", { name: "保存", exact: true }).isDisabled(),
  );
});

test("个人资料重新连接后仍保留未保存昵称，在线可单独保存签名", async (t) => {
  const { page, click } = await screen(t);
  const modal = page.getByRole("dialog");
  const nick = modal.getByLabel("显示昵称");
  await click("设置");
  await click("断开后修改");
  await nick.fill("新昵称");
  await click("网络与连接");
  await modal.getByRole("button", { name: "开始发现" }).click();
  await modal.getByRole("button", { name: "断开连接" }).waitFor();
  await click("个人资料");
  await modal.getByText(/昵称待保存/).waitFor();
  assert.equal(await nick.inputValue(), "DESKTOP-UT01");
  await modal.getByLabel("个性签名").fill("保持在线");
  await click("保存");
  await modal.getByText("其他资料已保存").waitFor();
  assert.equal(
    await page.evaluate(() => localStorage.getItem("utalk.nick")),
    null,
  );
  await modal.getByRole("button", { name: "断开后修改" }).click();
  await modal
    .getByRole("textbox", { name: "显示昵称", disabled: false })
    .waitFor();
  assert.equal(await nick.inputValue(), "新昵称");
  await click("保存");
  await modal.getByText("资料已保存", { exact: true }).waitFor();
  assert.equal(
    await page.evaluate(() => localStorage.getItem("utalk.nick")),
    "新昵称",
  );
  assert.equal(
    await page.evaluate(
      () =>
        window.calls.filter((c) => c.cmd === "own_card" && c.args.card).length,
    ),
    1,
  );
});

test("昵称默认跟随设备名称，保留自定义值，恢复默认后自动上线使用新设备名", async (t) => {
  const { page, click, shot } = await screen(t);
  const dialog = page.getByRole("dialog");
  const nick = dialog.getByLabel("显示昵称");
  const sentName = () =>
    page.evaluate(
      () => window.calls.find((c) => c.cmd === "connect")?.args.nick,
    );
  assert.equal(await sentName(), "DESKTOP-UT01");
  await click("设置");
  assert.equal(await nick.inputValue(), "DESKTOP-UT01");
  assert(await nick.isDisabled());
  await click("断开后修改");
  await nick.fill("前台小吴");
  await dialog.getByLabel("我的部门").fill("行政部");
  await dialog.getByLabel("个性签名").fill("接待来访");
  await click("保存");
  await dialog.getByText("资料已保存", { exact: true }).waitFor();
  assert.equal(await nick.inputValue(), "前台小吴");
  assert.equal(await page.evaluate(() => window.ownCard.signature), "接待来访");
  assert.equal(
    await page.evaluate(
      () =>
        window.calls.find((c) => c.cmd === "configure_network").args.prefs
          .department,
    ),
    "行政部",
  );
  await page.evaluate(() => {
    localStorage.setItem("test-device", "前台-PC02");
    localStorage.setItem("test-autostart", "yes");
  });
  await page.reload({ waitUntil: "networkidle" });
  assert.equal(await sentName(), "前台小吴");
  await click("设置");
  await click("断开后修改");
  await dialog
    .getByRole("textbox", { name: "显示昵称", disabled: false })
    .waitFor();
  assert.equal(await nick.inputValue(), "前台小吴");
  await shot("nickname-reset");
  await click("使用设备名称");
  assert.equal(await nick.inputValue(), "前台-PC02");
  await click("保存");
  await dialog.getByText("资料已保存", { exact: true }).waitFor();
  assert.equal(
    await page.evaluate(() => localStorage.getItem("utalk.nick")),
    null,
  );
  await page.evaluate(() => localStorage.setItem("test-device", "OFFICE-PC03"));
  await page.reload({ waitUntil: "networkidle" });
  assert.equal(await sentName(), "OFFICE-PC03");
  await page.locator("aside .profile").getByText("OFFICE-PC03").waitFor();
  await click("设置");
  await dialog.getByLabel("显示昵称").waitFor();
  assert.equal(await dialog.getByText("使用设备名称").count(), 0);
  await shot("nickname");
  await page.setViewportSize({ width: 390, height: 680 });
  assert(await dialog.evaluate((e) => e.scrollWidth <= e.clientWidth + 1));
  await shot("nickname-small");
});
