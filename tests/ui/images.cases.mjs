import test from "node:test";
import assert from "node:assert/strict";
import { screen } from "../support/screen.mjs";

test("会话增强：连续按方向键看图，双向旋转，切换时复位，窄窗口可操作", async (t) => {
  const { page, click, shot } = await screen(t);
  await page.evaluate(() => {
    window.imagePost();
    const pic = (uid, name) => ({
      uid,
      file: { name, size: 80, image: true },
      stage: "completed",
      outgoing: false,
      done: 80,
    });
    const first = pic("image", "样图.png");
    const second = pic("image37", "第二张.png");
    const third = pic("image38", "第三张.png");
    window.neighbors = {
      image: [null, second],
      image37: [first, third],
      image38: [second, null],
    };
  });
  await click("放大图片");
  const frame = page.locator(".picture-body");
  const next = frame.locator('button[aria-label="下一张"]:enabled');
  const heading = frame.locator(".picture-heading");
  await next.waitFor();
  await page.keyboard.press("ArrowRight");
  await heading.getByText("第二张.png").waitFor();
  await next.waitFor();
  await page.keyboard.press("ArrowRight");
  await heading.getByText("第三张.png").waitFor();
  await frame.locator('button[aria-label="旋转"]:enabled').waitFor();
  await page.keyboard.press("r");
  await heading.getByText(/90°/).waitFor();
  await page.keyboard.press("Shift+r");
  assert.doesNotMatch(await heading.innerText(), /°/);
  await page.setViewportSize({ width: 390, height: 680 });
  await click("逆时针旋转");
  await heading.getByText(/270°/).waitFor();
  await shot("chat-images");
  assert.ok(await frame.evaluate((el) => el.scrollWidth <= el.clientWidth + 1));
  await page.keyboard.press("ArrowLeft");
  await heading.getByText("第二张.png").waitFor();
  assert.doesNotMatch(await heading.innerText(), /°/);
  await click("上一张");
  await heading.getByText("样图.png").waitFor();
  assert.ok(await page.getByRole("button", { name: "上一张" }).isDisabled());
});

test("收藏图片表情、预览后取消、删除表情", async (t) => {
  const { page, click, menu, entry } = await screen(t);
  await page.evaluate(() => window.imagePost());
  await menu(36);
  await entry("收藏为表情");
  await page.getByText("已添加到自定义表情").waitFor();
  await click("表情");
  await click("发送自定义表情 1");
  await page.getByAltText("待发送图片").waitFor();
  await click("移除 自定义表情.png");
  await click("表情");
  await click("移除自定义表情 1");
  assert.equal(await page.getByText("自定义表情", { exact: true }).count(), 0);
  assert.equal(
    await page.evaluate(() =>
      window.calls.some((c) => c.cmd === "send_composition"),
    ),
    false,
  );
});

test("原生图片预览支持滚轮、拖拽和双击复位", async (t) => {
  const { page, click, shot } = await screen(t);
  await page.evaluate(() => window.presence("media"));
  await page.getByLabel("联系人列表").getByText("李川").click();
  await page.evaluate(() =>
    window.receiveNative("[图片]", {
      uid: "zoom-test",
      file: { name: "排期.png", size: 25000, image: true },
      stage: "completed",
      outgoing: false,
      path: "D:/Files/排期.png",
      done: 25000,
    }),
  );
  await click("放大图片");
  const view = page.locator(".picture-view");
  await view.locator("img").waitFor();
  await view.hover();
  await page.mouse.wheel(0, -200);
  await page.waitForFunction(() => {
    const view = document.querySelector(".picture-view");
    return view.scrollWidth > view.clientWidth;
  });
  const box = await view.boundingBox();
  await page.mouse.down();
  await page.mouse.move(box.x + 100, box.y + 100, { steps: 8 });
  await page.mouse.up();
  assert.ok(await view.evaluate((v) => v.scrollLeft > 0));
  await shot("zoom");
  await view.dblclick();
  await page.waitForFunction(() => {
    const view = document.querySelector(".picture-view");
    return view.scrollWidth === view.clientWidth;
  });
  await click("原始大小");
  const percent = page.locator(".picture-tools span");
  await page.getByText("100%", { exact: true }).waitFor();
  assert.equal(
    await view.locator("img").evaluate((el) => el.clientWidth),
    1440,
  );
  await click("旋转");
  assert.equal(await percent.textContent(), "100%");
  await page.keyboard.press("0");
  await page.waitForFunction(
    () => document.querySelector(".picture-tools span").textContent !== "100%",
  );
  await page.keyboard.press("1");
  await page.getByText("100%", { exact: true }).waitFor();
  await page.keyboard.press("-");
  await page.getByText("80%", { exact: true }).waitFor();
});
