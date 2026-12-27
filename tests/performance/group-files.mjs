// Run separately from the UI suite. Report end-to-frame times without machine-specific gates.
import assert from "node:assert/strict";
import test from "node:test";
import { screen } from "../support/screen.mjs";

test("一万张群文件卡片分批加载，成员进度连续变化时仍可搜索", async (t) => {
  const { page, click } = await screen(t);
  page.setDefaultTimeout(15000);
  await page.evaluate(async () => {
    window.groupTransfer();
    const { useSession } = await import("/src/stores/session.ts");
    const [card] = useSession.getState().transfers;
    const rows = Array.from({ length: 10_000 }, (_, i) => {
      const id = 10_000 - i;
      const deliveries = Array.from({ length: 8 }, (_, n) => ({
        member: { nick: "测试成员" + n, id: "id" + n, joined: true },
        status: n === 7 && id % 80 === 0 ? "failed" : "delivered",
        uid: id + "-" + n,
        individual: true,
      }));
      return {
        ...card,
        id,
        details: { ...card.details, deliveries, id: String(id) },
        item: {
          ...card.item,
          uid: id + "-0",
          file: { ...card.item.file, name: "样例-" + id + ".bin" },
        },
      };
    });
    const original = window.__TAURI_INTERNALS__.invoke;
    window.__TAURI_INTERNALS__.invoke = async (cmd, args) => {
      if (cmd !== "file_page") return original(cmd, args);
      const { before = Infinity, status, query } = args.filter;
      return rows
        .filter(
          (row) =>
            row.id < before &&
            row.item.file.name.includes(query) &&
            (status === "all" || (status === "attention" && row.id % 80 === 0)),
        )
        .slice(0, 100);
    };
    window.burst = async () => {
      const samples = [];
      const member = useSession.getState().progressByMember.member2;
      for (let i = 0; i < 30; i++) {
        const start = performance.now();
        useSession.setState({
          progressByMember: { member2: { ...member, done: 300000 + i } },
        });
        await new Promise(requestAnimationFrame);
        samples.push(performance.now() - start);
      }
      samples.sort((a, b) => a - b);
      return { median_ms: samples[15], p95_ms: samples[28] };
    };
  });
  const start = performance.now();
  await click("文件传输");
  await page.getByText("样例-9901.bin", { exact: true }).waitFor();
  const first = performance.now();
  await click("加载更早文件");
  await page.getByText("样例-9801.bin", { exact: true }).waitFor();
  const second = performance.now();
  const times = await page.evaluate(() => window.burst());
  assert.equal(
    await page.getByLabel("项目资料.zip 群发送进度").evaluate((el) => el.value),
    1048576 + 300029,
  );
  const input = page.getByLabel("搜索文件名");
  const typing = performance.now();
  const events = page.evaluate(() => window.burst());
  await input.fill("样例-8888");
  const typed = performance.now();
  await page.getByText("样例-8888.bin", { exact: true }).waitFor();
  const results = performance.now();
  await events;
  assert.equal(await input.inputValue(), "样例-8888");
  console.log(
    "group_progress_ms",
    JSON.stringify({
      first: first - start,
      more: second - first,
      ...times,
      input: typed - typing,
      results: results - typing,
    }),
  );
});
