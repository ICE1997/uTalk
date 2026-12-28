import test from "node:test";
import assert from "node:assert/strict";
import { screen } from "../support/screen.mjs";
import { savedNetworkPrefs, pasteImages } from "../support/actions.mjs";

test("原生群邀请要确认，等待群主期间禁发并可重试同步", async (t) => {
  const { page, click } = await screen(t);
  await page.evaluate(() => {
    window.presence("media", {
      groups: true,
      status: "available",
      signature: "",
      custom_avatar: false,
    });
    window.invite(true);
  });
  await click("群聊");
  await page.getByText("绘图小组").click();
  await click("查看邀请");
  await click("接受邀请");
  await page.getByText("等待群主上线并同步成员名单").waitFor();
  assert.equal(await page.getByLabel("输入消息").count(), 0);
  await click("查看群成员");
  await click("重新同步成员");
  await page.getByLabel("输入消息").waitFor();
  await click("群成员与管理");
  await click("退出群聊");
  await click("确认退出群聊");
  await page.locator(".offline-panel").getByText("已退出").waitFor();
});

test("同一群邀请 uTalk 和内网通，能力丢失时禁止提交并保留选择", async (t) => {
  const { page, click } = await screen(t);
  await page.evaluate(() => {
    window.presence(
      "media",
      {
        groups: true,
        status: "available",
        signature: "",
        custom_avatar: false,
      },
      "c".repeat(32),
    );
  });
  await click("群聊");
  await click("创建群聊");
  const dialog = page.getByRole("dialog");
  await dialog.getByLabel("群名称").fill("跨客户端项目组");
  await dialog.getByText("林清").click();
  await dialog.getByText("李川").click();
  await dialog.getByRole("alert").filter({ hasText: "不支持互通群" }).waitFor();
  const create = dialog.getByRole("button", { name: /^创建 · \d+ 人$/ });
  assert.ok(await create.isDisabled());
  await page.evaluate(() => window.groupChannel(true));
  await dialog.getByText(/内网通群 · 不加密/).waitFor();
  await page.evaluate(() => window.groupChannel(false));
  await dialog.getByRole("alert").filter({ hasText: "不支持互通群" }).waitFor();
  assert.ok(await create.isDisabled());
  await page.evaluate(() => window.groupChannel(true));
  await create.click();
  await dialog.waitFor({ state: "hidden" });
  const edits = await page.evaluate(() =>
    window.calls.filter((c) => c.cmd === "edit_room").map((c) => c.args.edit),
  );
  assert.equal(edits.length, 1);
  assert.match(edits[0].id, /^nwt:[0-9a-f]{32}$/);
  assert.deepEqual(edits[0].members, ["a".repeat(32), "c".repeat(32)]);
  await click("群成员与管理");
  await dialog.getByText(/3 人在线/).waitFor();
  await page.keyboard.press("Escape");
  await dialog.waitFor({ state: "hidden" });
  await click("选择文件");
  await click("发送");
  await dialog.getByText("发送文件", { exact: true }).waitFor();
  assert.equal(await dialog.getByLabel(/可靠传输/).count(), 0);
  await click("确认发送");
  await dialog.waitFor({ state: "hidden" });
  const draft = await page.evaluate(
    () =>
      window.calls.filter((c) => c.cmd === "send_composition").at(-1).args
        .draft,
  );
  assert.equal(draft.parts[0].kind, "file");
  await page.evaluate(() => {
    window.groupChannel(false);
    window.roomFile(false, true);
  });
  await page.locator('.line[data-id="124"]').getByText("已发送 0/1").click();
  await dialog.getByRole("button", { name: "重试", exact: true }).waitFor();
  assert.equal(await dialog.getByText("单聊补发").count(), 0);
});

test("统一建群只列出有群聊能力的设备，选择内网通成员后自动使用原生群", async (t) => {
  const { page, click, shot, menu, edit } = await screen(t);
  await page.evaluate(() => window.presence("media"));
  await click("群聊");
  await click("创建群聊");
  const dialog = page.getByRole("dialog");
  await dialog.getByText("林清").waitFor();
  assert.equal(await dialog.getByText("李川").count(), 0);
  assert.equal(
    await dialog.getByRole("group", { name: "群聊协议" }).count(),
    0,
  );
  await page.evaluate(() =>
    window.presence(
      "media",
      {
        groups: true,
        status: "available",
        signature: "",
        custom_avatar: false,
      },
      "c".repeat(32),
    ),
  );
  await dialog.getByText("李川").click();
  await dialog.getByLabel("群名称").fill("内网研发小组");
  await dialog.getByLabel("群公告").fill("周四 14 点开会，请带上测试结果。");
  await shot("native-group-create");
  await page.setViewportSize({ width: 390, height: 680 });
  assert(await dialog.evaluate((el) => el.scrollWidth <= el.clientWidth + 1));
  await shot("native-group-small");
  await page.setViewportSize({ width: 1080, height: 720 });
  await dialog.getByRole("button", { name: /^创建 · \d+ 人$/ }).click();
  await edit.fill("收到，周四见。");
  await click("发送");
  const create = await page.evaluate(
    () => window.calls.find((c) => c.cmd === "edit_room").args.edit,
  );
  assert.match(create.id, /^nwt:[0-9a-f]{32}$/);
  assert.deepEqual(create.members, ["c".repeat(32)]);
  await page.getByText("已发送 1/1").click();
  await dialog.getByText(/无送达回执/).waitFor();
  await page.keyboard.press("Escape");
  await menu(11);
  await page.getByRole("menuitem", { name: "撤回" }).click();
  await dialog.getByText(/仅在线设备会撤回/).waitFor();
  await shot("native-recall");
  await click("确认撤回");
  await page.locator('.line[data-id="11"]').getByText(/撤回/).waitFor();
  await page.evaluate(() => window.roomFile());
  const fileLine = page.locator('.line[data-id="12"]');
  await fileLine.getByText("已发送 1/1").click();
  await dialog.getByText(/平均 512 KB\/s · 从头重传，沿用 0 B/).waitFor();
  await page.keyboard.press("Escape");
  await menu(12);
  await page.getByRole("menuitem", { name: "撤回" }).click();
  await dialog.getByText(/停止分享并请在线成员撤回/).waitFor();
  await shot("native-file-recall");
  await click("确认撤回");
  await fileLine.getByText(/撤回/).waitFor();
  assert.equal(await fileLine.getByText("评审附件.bin").count(), 0);
  await page.getByRole("button", { name: "截图", exact: true }).waitFor();
  await shot("native-group-chat");
  await edit.fill("@李");
  await page.getByRole("option", { name: "@李川" }).waitFor();
  await shot("mentions");
  await edit.press("Enter");
  assert.match(await edit.innerText(), /@李川/);
  await page.keyboard.insertText(" 请看");
  await pasteImages(edit, 1);
  await page.getByAltText("待发送图片").waitFor();
  await page.keyboard.insertText("a@李川 不能误识别");
  await click("发送");
  await dialog.getByText(/连续的文字和图片合为一条/).waitFor();
  await click("确认发送");
  await dialog.waitFor({ state: "hidden" });
  const mixed = await page.evaluate(
    () =>
      window.calls.filter((c) => c.cmd === "send_composition").at(-1).args
        .draft,
  );
  assert.equal(mixed.room.id, create.id);
  assert.deepEqual(
    mixed.parts.map((p) => p.kind),
    ["text", "image", "text"],
  );
  assert.equal(mixed.parts[0].mentions.length, 1);
  assert.equal(mixed.parts[2].mentions.length, 0);
  await click("提及成员");
  await dialog.getByLabel("搜索群成员").fill("李川");
  await dialog.getByText("@李川").click();
  assert.match(await edit.innerText().then((s) => s.trimEnd()), /@李川/);
  await edit.fill("");
  for (const [label, token] of [
    ["选择文件", "picked"],
    ["选择文件夹", "folder-token"],
  ]) {
    await edit.fill("附件说明 " + token);
    await edit.press("End");
    await click(label);
    await click("发送");
    const direct = dialog.getByLabel(/可靠传输/);
    const remember = dialog.getByLabel("记住本群发送方式");
    if (token === "picked") {
      await dialog.getByText(/离线成员不补发/).waitFor();
      assert.equal(await direct.isChecked(), false);
      await direct.check();
      await remember.check();
    } else {
      assert.equal(await direct.isChecked(), true);
      assert.equal(await remember.isChecked(), true);
      await remember.uncheck();
      await shot("native-group-folder");
    }
    await dialog.getByText(/成员在单聊接收/).waitFor();
    const auto = dialog.getByLabel(/24 小时内补发给离线成员（仅本次）/);
    assert.equal(await auto.isChecked(), false);
    if (token === "picked") await auto.check();
    await click("确认发送");
    await dialog.waitFor({ state: "hidden" });
    const args = await page.evaluate(
      () =>
        window.calls.filter((c) => c.cmd === "send_composition").at(-1).args
          .draft,
    );
    assert.equal(args.parts[0].text, "附件说明 " + token);
    assert.equal(args.parts[1].kind, "memberFile");
    assert.equal(args.parts[1].automatic, token === "picked");
    assert.equal(args.room.id, create.id);
    assert.equal(args.room.version, create.version + 1);
    assert.deepEqual(
      args.parts.slice(1).map((p) => p.token),
      [token],
    );
  }
  await click("选择文件");
  await click("发送");
  assert.equal(await dialog.getByLabel(/可靠传输/).isChecked(), false);
  await click("确认发送");
  await dialog.waitFor({ state: "hidden" });
  assert.equal(
    await page.evaluate(
      () =>
        window.calls.filter((c) => c.cmd === "send_composition").at(-1).args
          .draft.parts[0].kind,
    ),
    "file",
  );
  await page.evaluate(() => window.roomFile(true));
  const memberLine = page.locator('.line[data-id="123"]');
  await memberLine.getByText("逐人发送 · 单聊接收").waitFor();
  await memberLine.getByText("已发送 0/1").click();
  await dialog.getByText(/请对方选「续传」/).waitFor();
  await dialog.getByText(/自动补发至 /).waitFor();
  await click("批量重试未完成成员（1）");
  await dialog.getByText("已重新邀请 1 人").waitFor();
  await click("取消补发");
  assert.deepEqual(
    await page.evaluate(
      () => window.calls.find((c) => c.cmd === "cancel_group_job").args,
    ),
    { uid: "member-task", recipient: "member-task" },
  );
  await click("重试");
  assert.deepEqual(
    await page.evaluate(
      () => window.calls.find((c) => c.cmd === "retry_group_file").args,
    ),
    {
      uid: "member-task",
      recipient: "member-task",
    },
  );
  await page.keyboard.press("Escape");
  await menu(123);
  assert.equal(await page.getByRole("menuitem", { name: "撤回" }).count(), 0);
  await page.keyboard.press("Escape");
  await page.evaluate(() => window.roomFile(false, true));
  await page.locator('.line[data-id="124"]').getByText("已发送 0/1").click();
  await click("单聊补发");
  await dialog.getByText(/首次补发可能从头下载，单聊邀请无法撤回/).waitFor();
  await click("返回");
  assert.equal(
    await page.evaluate(
      () => window.calls.filter((c) => c.cmd === "retry_group_file").length,
    ),
    1,
  );
  await click("单聊补发");
  await click("确认单聊补发");
  assert.deepEqual(
    await page.evaluate(
      () =>
        window.calls.filter((c) => c.cmd === "retry_group_file").at(-1).args,
    ),
    {
      uid: "group-id",
      recipient: "failed-recipient",
      toDirect: true,
    },
  );
  await page.keyboard.press("Escape");
  await page.evaluate(() => window.roomIncoming());
  const resumable = page.locator('.line[data-id="125"]');
  await resumable.getByText("已保留 512 KB，可继续").waitFor();
  await resumable.getByRole("button", { name: "继续" }).click();
  assert.deepEqual(
    await page.evaluate(
      () =>
        window.calls.filter((c) => c.cmd === "retry_group_file").at(-1).args,
    ),
    { uid: "in-resume" },
  );
  const plain = page.locator('.line[data-id="126"]');
  await plain.getByText(/已保留 512 KB，重试接收时选原目录可续传/).waitFor();
  await plain.getByRole("button", { name: "重试接收" }).waitFor();
  await click("群成员与管理");
  await dialog.getByText(/2 人在线/).waitFor();
  await shot("native-group-panel");
  const search = dialog.getByLabel("搜索群成员");
  await search.fill("没有这个人");
  await dialog.getByText("没有匹配的群成员").waitFor();
  await search.fill("CCCCCC");
  await dialog.getByText("李川", { exact: true }).waitFor();
  assert.equal(await dialog.locator(".room-row").count(), 1);
  await click("分别发送文件");
  await dialog.getByText(/分别发送到单聊/).waitFor();
  await dialog.getByText("收件人 1 / 32").waitFor();
  assert.equal(await dialog.getByText("陈松").count(), 0);
  assert.equal(
    await page.evaluate(
      () => window.calls.filter((c) => c.cmd === "send_batch").length,
    ),
    0,
  );
});

test("仅内网通原生模式显示实际服务端口，可建原生群且保留原生单聊", async (t) => {
  const { page, click, shot } = await screen(t);
  await click("设置");
  await click("网络与连接");
  await click("高级设置");
  const modal = page.getByRole("dialog");
  await modal.getByLabel("通信网卡").waitFor();
  const protocols = modal.getByRole("radiogroup", { name: "通信协议" });
  const radio = (name) => protocols.getByRole("radio", { name, exact: true });
  const modes = ["兼容模式", "仅内网通", "关闭内网通"];
  assert.ok(await radio("兼容模式").isChecked());
  for (const name of modes) assert.ok(await radio(name).isDisabled());
  await modal.getByRole("button", { name: "断开连接" }).click();
  await modal.getByRole("button", { name: "开始发现" }).waitFor();
  for (const name of modes) assert.ok(await radio(name).isEnabled());
  await radio("仅内网通").click();
  await modal.getByText("已保存", { exact: true }).waitFor();
  assert.ok(await radio("仅内网通").isChecked());
  const { nwt, nativeOnly } = await savedNetworkPrefs(page);
  assert.deepEqual([nwt, nativeOnly], [true, true]);
  await modal.getByText(/消息不加密，停用飞鸽/).waitFor();
  await shot("native-mode");
  await modal.getByRole("button", { name: "开始发现" }).click();
  await modal
    .locator(".link-summary")
    .getByText("仅内网通", { exact: true })
    .waitFor();
  for (const name of modes) assert.ok(await radio(name).isDisabled());
  await page.evaluate(() => window.presence("media"));
  await click("返回网络与连接");
  await click("网络诊断");
  await modal.getByText("仅内网通 · 不监听 2425").waitFor();
  await modal.getByText("连接日志", { exact: true }).click();
  // Named, without the port.
  await modal.getByText(/\S+ {2}192\.0\.2\.13 {2}内网通已连接$/).waitFor();
  await shot("native-ports");
  await page.setViewportSize({ width: 390, height: 680 });
  assert(await modal.evaluate((el) => el.scrollWidth <= el.clientWidth + 1));
  await shot("native-ports-small");
  await page.setViewportSize({ width: 1080, height: 720 });
  await page.keyboard.press("Escape");
  await click("群聊");
  await click("创建群聊");
  await modal.getByText(/内网通群 · 不加密/).waitFor();
  assert.equal(
    await modal.getByRole("button", { name: "uTalk 群" }).count(),
    0,
  );
  await click("取消");
  await click("联系人");
  await page.getByLabel("联系人列表").getByText("李川").click();
  await page.getByLabel("输入消息").waitFor();
  await page.locator('[title^="192.0.2.13:9012"]').waitFor();
});
