import test from "node:test";
import assert from "node:assert/strict";
import { screen } from "../support/screen.mjs";

// Synthetic digests and images only; no 内网通 artwork in tests.
const smile = "1".repeat(32);
const grin = "3".repeat(32);
const unknown = "f".repeat(32);
const faces = [
  {
    name: "微笑",
    id: 1251,
    index: 1,
    image: smile,
    thumb: "2".repeat(32),
    file: "101.gif",
  },
  {
    name: "偷笑",
    id: 1252,
    index: 2,
    image: grin,
    thumb: "4".repeat(32),
    file: "102.gif",
  },
];

test("内网通表情：设置导入与移除，时间线显示，选择器插入后发送标记", async (t) => {
  const { page, click, edit, shot } = await screen(t);
  const settingsShot = () => shot("classic-faces-settings");
  await page.evaluate((list) => (window.nextFaces = list), faces);
  await click("设置");
  await click("外观与聊天");
  const dialog = page.getByRole("dialog");
  await dialog.getByText("内网通表情").waitFor();
  assert.equal(await dialog.getByText(/\d+ 个$/).count(), 0);
  await click("导入内网通表情");
  await dialog.getByText("2 个").waitFor();
  await settingsShot();
  await page.keyboard.press("Escape");
  await dialog.waitFor({ state: "hidden" });

  await page.evaluate(
    ([a, b]) => {
      window.presence("chat");
      window.receiveNative("[表情:" + a + "]收到[表情:" + b + "]");
      window.receiveNative("[表情:" + a + "]");
    },
    [smile, unknown],
  );
  await page.getByLabel("联系人列表").getByText("李川").click();
  const lines = page.locator(".messages .line");
  const mixed = lines.filter({ hasText: "收到" });
  const face = mixed.locator("img.classic-face");
  await face.waitFor();
  assert.equal(await face.getAttribute("title"), "微笑");
  assert.equal(await face.getAttribute("data-large"), null);
  const missing = mixed.locator(".classic-face-missing");
  assert.equal(await missing.innerText(), "[表情]");
  assert.match(await missing.getAttribute("title"), new RegExp(unknown));
  await lines.last().locator("img.classic-face[data-large]").waitFor();
  await click("表情");
  const picker = page.getByLabel("Emoji 表情");
  await picker.getByRole("button", { name: "内网通", exact: true }).click();
  await picker.locator(".classic-faces img").first().waitFor();
  await shot("classic-faces");
  await picker.getByRole("button", { name: "偷笑" }).click();
  await edit.locator(".compose-face img").waitFor();
  await edit.press("End");
  await page.keyboard.insertText("好");
  await edit.press("Enter");
  await page.waitForFunction(() =>
    window.calls.some((c) => c.cmd === "send_message"),
  );
  assert.equal(
    await page.evaluate(
      () => window.calls.find((c) => c.cmd === "send_message").args.text,
    ),
    "[表情:" + grin + "]好",
  );
  await lines.last().locator('img.classic-face[title="偷笑"]').waitFor();

  await click("设置");
  await click("外观与聊天");
  await dialog.getByText("2 个").waitFor();
  await dialog.getByRole("button", { name: "移除", exact: true }).click();
  await dialog
    .getByRole("button", { name: "移除", exact: true })
    .waitFor({ state: "detached" });
  assert.equal(await dialog.getByText("2 个").count(), 0);
  await page.keyboard.press("Escape");
  await mixed.locator("img.classic-face").waitFor({ state: "detached" });
  assert.equal(await mixed.locator(".classic-face-missing").count(), 2);
});
