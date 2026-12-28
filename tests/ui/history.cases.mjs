import test from "node:test";
import assert from "node:assert/strict";
import { screen } from "../support/screen.mjs";

test("全局文件检索、收藏、定位、复制、多选与转发确认", async (t) => {
  const { page, click, entry, menu, shot } = await screen(t);
  await menu(4);
  await entry("复制");
  assert.equal(
    await page.evaluate(() => window.copied),
    "周五可以发第一版吗？",
  );
  const contrast = () =>
    page.locator(".saved-sticker").evaluate((el) => {
      const rgb = (v) =>
        v
          .match(/[\d.]+/g)
          .slice(0, 3)
          .map(Number);
      const lum = (v) =>
        rgb(v)
          .map((c) => c / 255)
          .map((c) => (c <= 0.03928 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4))
          .reduce((a, c, i) => a + c * [0.2126, 0.7152, 0.0722][i], 0);
      const s = getComputedStyle(el);
      const [a, b] = [lum(s.color), lum(s.backgroundColor)].sort(
        (x, y) => y - x,
      );
      return (a + 0.05) / (b + 0.05);
    });
  assert.ok((await contrast()) >= 4.5, "copied notice is readable");
  await page.evaluate(() => document.documentElement.classList.add("dark"));
  assert.ok(
    (await contrast()) >= 4.5,
    "copied notice is readable in dark mode",
  );
  await page.evaluate(() => document.documentElement.classList.remove("dark"));
  await menu(4);
  await entry("收藏");
  await click("收藏夹");
  await page.locator(".result-row").first().waitFor();
  await page.locator(".result-row button").first().click();
  await page.locator('.located[data-id="4"]').waitFor();
  await page.keyboard.press("Control+k");
  await page.getByRole("searchbox", { name: "全局搜索" }).fill("排期");
  await page.waitForFunction(
    () => document.querySelectorAll(".result-row").length === 2,
  );
  await shot("search");
  await click("文件与图片");
  await page.locator(".result-row button").first().click();
  await page.locator('.located[data-id="3"]').waitFor();
  await menu(3);
  await entry("多选");
  await page.locator('.line[data-id="2"]').click();
  await click("转发");
  await page.getByRole("dialog").getByText("陈松").click();
  assert(
    !(await page.evaluate(() =>
      window.calls.some((c) => c.cmd === "forward_file"),
    )),
  );
  await shot("forward");
  await click("确认转发");
  await page.waitForFunction(() =>
    window.calls.some((c) => c.cmd === "forward_file"),
  );
  assert.deepEqual(
    await page.evaluate(() =>
      window.calls
        .filter((c) => ["send_message", "forward_file"].includes(c.cmd))
        .map((c) => c.cmd),
    ),
    ["send_message", "forward_file"],
  );
});

test("全局搜索边输入边查找，结果不闪成空白或“未找到”", async (t) => {
  const { page } = await screen(t);
  await page.keyboard.press("Control+k");
  const box = page.getByRole("searchbox", { name: "全局搜索" });
  await box.waitFor();
  await page.evaluate(() => {
    window.flashes = [];
    new MutationObserver(() => {
      const text = document.querySelector(".palette")?.textContent ?? "";
      if (/未找到匹配的内容|查找中/.test(text)) window.flashes.push(text);
    }).observe(document.body, {
      subtree: true,
      childList: true,
      characterData: true,
    });
  });
  await box.pressSequentially("周五可以", { delay: 60 });
  await page.locator(".result-row").first().waitFor();
  await box.press("End");
  await box.pressSequentially("发", { delay: 60 });
  await page.waitForTimeout(400);
  assert.deepEqual(await page.evaluate(() => window.flashes), []);
});

test("导出、免打扰、删除确认与移除会话", async (t) => {
  const { page, click, entry, menu } = await screen(t);
  await click("会话设置");
  await entry("消息免打扰");
  await page.locator('header [aria-label="消息免打扰"]').waitFor();
  await click("会话设置");
  await entry("导出聊天记录");
  await click("HTML 网页");
  await click("选择保存位置");
  await page.getByText(/已导出 4 条/).waitFor();
  await click("完成");
  await click("会话设置");
  await entry("清空聊天记录");
  await click("取消");
  assert.equal(await page.locator(".line").count(), 4);
  await menu(2);
  await entry("删除");
  await click("确认删除");
  await page.waitForFunction(
    () => document.querySelectorAll(".line").length === 3,
  );
  await click("会话设置");
  await entry("移除会话");
  await click("确认移除");
  await click("会话");
  await page.getByText("林清", { exact: true }).waitFor({ state: "hidden" });
  await click("联系人");
  await page.getByText("林清", { exact: true }).click();
  await page.waitForFunction(
    () => document.querySelectorAll(".line").length === 3,
  );
  await click("会话设置");
  await entry("清空聊天记录");
  await click("确认清空");
  await page.getByText("暂无消息").waitFor();
});

test("个人置顶和稍后提醒各自生效，定位、完成与删除同步", async (t) => {
  const { page, menu, entry, click, shot } = await screen(t);
  await menu(1);
  await entry("个人置顶");
  await page
    .locator(".personal-pin")
    .getByText(/明天上午/)
    .waitFor();
  await menu(1);
  await entry("稍后提醒");
  await click("5 分钟后");
  await menu(4);
  await entry("个人置顶");
  await page.locator(".personal-pin").getByText(/周五/).waitFor();
  await page.evaluate(() => window.fireReminders());
  await page.locator(".due-toast").waitFor();
  await shot("due");
  await page.locator(".due-toast button").first().click();
  await page.locator(".phrase-insert").click();
  await page.locator('.located[data-id="1"]').waitFor();
  await click("消息提醒");
  await click("完成提醒");
  await page.getByText(/暂无提醒/).waitFor();
  await page.keyboard.press("Escape");
  await page.getByRole("dialog").waitFor({ state: "detached" });
  await menu(4);
  await entry("删除");
  await click("确认删除");
  await page.locator(".personal-pin").waitFor({ state: "detached" });
});

test("按日期跳过空白日并加载后续消息，不在跳转时标记已读", async (t) => {
  const { page, click } = await screen(t);
  await page.evaluate(() => {
    window.shortContext = true;
  });
  await click("搜索聊天记录");
  await click("按日期跳转");
  const dialog = page.getByRole("dialog");
  await dialog.getByLabel("聊天日期").fill("2000-01-01");
  await dialog.getByText("当天没有记录").waitFor();
  assert.ok(
    await dialog.getByRole("button", { name: "跳到当天首条" }).isDisabled(),
  );
  await click("下个有记录的日期");
  await dialog.getByText(/当天 [1-4] 条记录/).waitFor();
  const reads = await page.evaluate(
    () => window.calls.filter((c) => c.cmd === "mark_read").length,
  );
  await click("跳到当天首条");
  await page.locator('.located[data-id="1"]').waitFor();
  await click("加载后续消息");
  await page
    .getByText("周五可以发第一版吗？", { exact: true })
    .first()
    .waitFor();
  assert.equal(
    await page.evaluate(
      () => window.calls.find((c) => c.cmd === "history_after").args.after,
    ),
    2,
  );
  assert.equal(
    await page.evaluate(
      () => window.calls.filter((c) => c.cmd === "mark_read").length,
    ),
    reads,
  );
});
