import test from "node:test";
import assert from "node:assert/strict";
import { screen } from "../support/screen.mjs";

const native = "192.0.2.13:2425";
const commands = (page, cmd) =>
  page.evaluate(
    (cmd) => window.calls.filter((c) => c.cmd === cmd).map((c) => c.args),
    cmd,
  );

async function openNative(page) {
  await page.evaluate(() => window.presence("chat"));
  await page.getByLabel("联系人列表").getByText("李川").click();
  await page.getByLabel("输入消息").waitFor();
}

test("振屏：内网通单聊可发送，显示一行提示，30 秒内再发给出提示", async (t) => {
  const { page } = await screen(t);
  // 林清 is an IPMsg contact: no 振屏.
  assert.equal(await page.getByRole("button", { name: "振屏" }).count(), 0);
  await openNative(page);
  await page.getByRole("button", { name: "振屏", disabled: false }).click();
  const lines = page.locator(".shake-line");
  await lines.getByText("你发送了一个振屏", { exact: true }).waitFor();
  const [sent] = await commands(page, "send_shake");
  assert.equal(sent.key, native);
  assert.equal(sent.peer.nwt_uid, "a".repeat(32));
  // The sender's own window shakes too; the page shakes when it cannot move.
  await page.waitForFunction(() =>
    window.calls.some((c) => c.cmd === "shake_window"),
  );
  await page.locator("#root.shaking").waitFor({ state: "attached" });
  await page.getByRole("button", { name: "振屏", disabled: false }).click();
  await page.getByRole("alert").getByText("振屏太频繁，稍后再试").waitFor();
  assert.equal(await lines.count(), 1);
  // Not a message: nothing to search, no last-message preview.
  assert.equal(await page.locator(".messages .line").count(), 0);
  await page.evaluate((key) => window.peerOffline(key), native);
  assert.equal(
    await page.getByRole("button", { name: "振屏", disabled: false }).count(),
    0,
  );
});

test("振屏：收到时显示提示并振动窗口，不计未读", async (t) => {
  const { page } = await screen(t);
  await page.evaluate(() => window.presence("chat"));
  const list = page.getByLabel("联系人列表");
  await list.getByText("李川").waitFor();
  await page.evaluate(() => window.receiveShake());
  await page.waitForFunction(() =>
    window.calls.some((c) => c.cmd === "shake_window"),
  );
  await page.locator("#root.shaking").waitFor({ state: "attached" });
  assert.deepEqual(
    await page.evaluate(
      () => window.calls.find((c) => c.cmd === "shake_window").args,
    ),
    { raise: true },
    "a received shake raises the window first",
  );
  assert.equal(
    await list.locator(".unread").count(),
    0,
    "a shake is not unread",
  );
  await list.getByText("李川").click();
  await page
    .locator(".shake-line")
    .getByText("对方发送了一个振屏", { exact: true })
    .waitFor();
  await page.evaluate(() => (window.windowMoves = true));
  await page.waitForFunction(
    () => !document.getElementById("root").classList.contains("shaking"),
  );
  await page.evaluate(() => window.receiveShake());
  await page.waitForFunction(
    () => window.calls.filter((c) => c.cmd === "shake_window").length === 2,
  );
  assert.equal(await page.locator(".shake-line").count(), 2);
  // The native window moved, so the page itself stays still.
  assert.equal(await page.locator("#root.shaking").count(), 0);
});

test("振屏：窗口不在前台时切到对方会话，但不打断正在写的草稿", async (t) => {
  const { page } = await screen(t);
  await page.evaluate(() => window.presence("chat"));
  const list = page.getByLabel("联系人列表");
  await list.getByText("林清").click();
  const input = page.getByLabel("输入消息");
  await input.fill("写到一半");
  await page.evaluate(() => (document.hasFocus = () => false));
  await page.evaluate(() => window.receiveShake());
  await page.waitForFunction(() =>
    window.calls.some((c) => c.cmd === "shake_window"),
  );
  const header = page.locator(".conversation > header");
  await header.getByText("林清").waitFor();
  assert.equal(await header.getByText("李川").count(), 0);
  await input.fill("");
  // WebKit applies the edit a moment later: shake once the draft is gone.
  await page.waitForFunction(
    () => !Object.keys(localStorage).some((k) => k.startsWith("utalk.draft.")),
  );
  await page.evaluate(() => window.receiveShake());
  await header.getByText("李川").waitFor();
});

test("振屏：关闭接受振屏后只显示提示，不振动", async (t) => {
  const { page, click } = await screen(t);
  await click("设置");
  await click("桌面与文件");
  const accept = page.getByRole("switch", { name: "接受振屏" });
  await page
    .getByRole("switch", { name: "接受振屏", checked: true, disabled: false })
    .waitFor();
  await accept.click();
  await page
    .getByRole("switch", { name: "接受振屏", checked: false, disabled: false })
    .waitFor();
  assert.deepEqual(
    await page.evaluate(
      () => window.calls.findLast((c) => c.cmd === "set_desktop_setting").args,
    ),
    { setting: "acceptShake", enabled: false },
  );
  await page.keyboard.press("Escape");
  await openNative(page);
  await page.evaluate(() => window.receiveShake());
  await page
    .locator(".shake-line")
    .getByText("对方发送了一个振屏", { exact: true })
    .waitFor();
  // Give a shake the chance to start before checking that none did.
  await page.waitForFunction(() =>
    window.calls.some((c) => c.cmd === "desktop_settings"),
  );
  await page.waitForTimeout(200);
  assert.deepEqual(await commands(page, "shake_window"), []);
  assert.equal(await page.locator("#root.shaking").count(), 0);
});

test("振屏：提示行保存在聊天记录里，切换会话或重新打开后仍在，且不重复", async (t) => {
  const { page } = await screen(t);
  await openNative(page);
  await page.getByRole("button", { name: "振屏", disabled: false }).click();
  const lines = page.locator(".shake-line");
  await lines.getByText("你发送了一个振屏", { exact: true }).waitFor();
  await page.evaluate(() => window.receiveShake());
  await lines.getByText("对方发送了一个振屏", { exact: true }).waitFor();
  // Leave and come back: the lines come from the stored history.
  await page.getByLabel("联系人列表").getByText("林清").click();
  await page.getByLabel("输入消息").waitFor();
  assert.equal(await lines.count(), 0);
  await page.getByLabel("联系人列表").getByText("李川").click();
  await lines.getByText("对方发送了一个振屏", { exact: true }).waitFor();
  assert.deepEqual(await lines.allTextContents(), [
    "你发送了一个振屏",
    "对方发送了一个振屏",
  ]);
  // A reload keeps them as well (the mock's store survives in the page).
  assert.equal(
    await page.evaluate(() => window.storedShakes["192.0.2.13:2425"].length),
    2,
  );
});

test("密聊：支持时可开启，发出的文字不入记录，离开会话后关闭", async (t) => {
  const { page, shot } = await screen(t);
  await openNative(page);
  // The card did not declare HIDE_RECORD: no toggle.
  assert.equal(await page.getByRole("button", { name: "密聊" }).count(), 0);
  await page.evaluate(() =>
    window.presence("chat", {
      hide_record: true,
      groups: false,
      status: null,
      signature: "",
      custom_avatar: false,
    }),
  );
  const toggle = page.getByRole("button", { name: "密聊", exact: true });
  await toggle.click();
  assert.equal(await toggle.getAttribute("aria-pressed"), "true");
  const hint = page.locator(".rich-placeholder");
  await hint.getByText("发密聊给 李川").waitFor();
  await shot("secret-on");
  await toggle.click();
  await hint.getByText("发消息给 李川").waitFor();
  await toggle.click();
  const input = page.getByLabel("输入消息");
  await input.fill("看完即焚");
  await input.press("Enter");
  const line = page.locator('.secret-line[data-mine="true"]');
  await line.getByText("看完即焚", { exact: true }).waitFor();
  await line.getByText("不保存").waitFor();
  assert.equal(
    await page.locator(".messages .line:not(.secret-line)").count(),
    0,
  );
  await page.evaluate(() => (window.secretLost = true));
  await input.fill("没收到");
  await input.press("Enter");
  await line.getByText("未确认送达").waitFor();
  await page.getByLabel("联系人列表").getByText("林清").click();
  await page.getByLabel("联系人列表").getByText("李川").click();
  await page.getByLabel("输入消息").waitFor();
  assert.equal(await line.count(), 0);
  assert.equal(await toggle.getAttribute("aria-pressed"), "false");
});

test("密聊：对方离线时不改走普通发送，草稿不落盘，离开会话即清除", async (t) => {
  const { page } = await screen(t);
  await openNative(page);
  await page.evaluate(() =>
    window.presence("chat", {
      hide_record: true,
      groups: false,
      status: null,
      signature: "",
      custom_avatar: false,
    }),
  );
  await page.getByRole("button", { name: "密聊", exact: true }).click();
  const input = page.getByLabel("输入消息");
  await input.fill("口令 123");
  const stored = () =>
    page.evaluate(() =>
      Object.keys(localStorage).filter((k) => k.startsWith("utalk.draft.")),
    );
  assert.deepEqual(await stored(), []);
  await page.evaluate((key) => window.peerOffline(key), native);
  await page.getByText("对方离线，无法密聊").waitFor();
  await input.press("Enter");
  for (const cmd of ["send_message", "enqueue_text", "send_secret"])
    assert.deepEqual(await commands(page, cmd), [], cmd);
  await page.getByLabel("联系人列表").getByText("林清").click();
  await page.getByLabel("联系人列表").getByText("李川").click();
  assert.equal(await page.getByLabel("输入消息").textContent(), "");
  assert.deepEqual(await stored(), []);
});

test("密聊：内网通密聊消息显示为不保存，离开会话后消失", async (t) => {
  const { page } = await screen(t);
  await openNative(page);
  await page.evaluate(() => window.receiveSecret("只看一次"));
  const line = page.locator(".secret-line");
  await line.getByText("只看一次", { exact: true }).waitFor();
  await line.getByText("不保存").waitFor();
  // Not a message: no menu, no unread, nothing stored.
  assert.equal(
    await page.locator(".messages .line:not(.secret-line)").count(),
    0,
  );
  await page.getByLabel("联系人列表").getByText("林清").click();
  await page.getByLabel("联系人列表").getByText("李川").click();
  await page.getByLabel("输入消息").waitFor();
  assert.equal(await line.count(), 0);
});

test("密聊：从搜索结果跳到别的会话，回来后只看一次的消息已消失", async (t) => {
  const { page } = await screen(t);
  await openNative(page);
  await page.evaluate(() => window.receiveSecret("只看一次"));
  const line = page.locator(".secret-line");
  await line.getByText("只看一次", { exact: true }).waitFor();
  await page.keyboard.press("Control+k");
  await page.getByRole("searchbox", { name: "全局搜索" }).fill("评审");
  await page.locator(".result-row button").first().click();
  await page.locator('.located[data-id="5"]').waitFor();
  await page.getByLabel("联系人列表").getByText("李川").click();
  await page.getByLabel("输入消息").waitFor();
  assert.equal(await line.count(), 0);
});
