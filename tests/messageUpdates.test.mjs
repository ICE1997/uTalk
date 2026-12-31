import test from "node:test";
import assert from "node:assert/strict";
import { collapseMoves, groupMessages } from "../src/lib/messageTimeline.ts";
import {
  mergeMessages,
  updateMessages,
  updateTransfer,
} from "../src/stores/session/messageUpdates.ts";

const midnight = new Date(2025, 0, 2).getTime();
const message = (id, at = midnight + id * 1000) => ({
  id,
  at,
  text: String(id),
  status: "delivered",
});
const timeline = (messages, options) =>
  groupMessages(messages, {
    anchor: 0,
    selecting: false,
    searching: false,
    ...options,
  });

test("按序追加与乱序到达均保持顺序，分页重叠时保留实时消息", () => {
  const history = [message(1), message(3)];
  const live = { ...message(3), recalled: true };
  const appended = mergeMessages(history, [message(4)]);
  assert.deepEqual(
    appended.map((m) => m.id),
    [1, 3, 4],
  );
  assert.deepEqual(mergeMessages(appended, [message(2), live]), [
    message(1),
    message(2),
    live,
    message(4),
  ]);
  assert.deepEqual(mergeMessages(history, [live]), [message(1), live]);
  assert.deepEqual(history, [message(1), message(3)]);
});

test("跨本地午夜、相隔五分钟和未读起点的分隔互不干扰", () => {
  const rows = timeline(
    [
      message(1, midnight - 1000),
      message(2),
      message(3),
      message(4),
      message(5, midnight + 304000),
    ],
    { firstUnread: 4 },
  );
  assert.deepEqual(
    rows.map((r) => !!r.date),
    [true, true, false, false, true],
  );
  assert.notEqual(rows[0].date, rows[1].date);
  assert.deepEqual(
    rows.map((r) => r.grouped),
    [false, false, true, false, false],
  );
  assert.deepEqual(
    rows.filter((r) => r.unread).map((r) => r.messages[0].id),
    [4],
  );
});

test("相册最多九张，搜索、原生图文边界、未读和撤回定位保持独立", () => {
  const photo = (id) => ({
    ...message(id),
    transfer: { file: { image: true, size: 128 }, stage: "completed" },
  });
  const images = Array.from({ length: 10 }, (_, i) => photo(i + 1));
  const sizes = (rows) => rows.map((r) => r.messages.length);
  assert.deepEqual(sizes(timeline(images)), [9, 1]);
  assert.deepEqual(sizes(timeline(images, { firstUnread: 4 })), [3, 7]);
  assert.equal(timeline(images, { searching: true }).length, 10);
  const doc = [
    { ...photo(2), document_id: "doc" },
    { ...message(3), document_id: "doc" },
  ];
  assert.deepEqual(sizes(timeline([photo(1), ...doc, photo(4)])), [1, 2, 1]);
  const recalled = doc.map((m) => ({ ...m, recalled: true }));
  assert.equal(timeline(recalled).length, 1);
  assert.equal(timeline(recalled, { anchor: 3 }).length, 2);
  assert.equal(timeline(recalled, { selecting: true }).length, 2);
});

test("换址记录按时间插在消息之间，打断分组和相册", () => {
  const move = (at) => ({ from: "192.0.2.10", to: "192.0.2.20", at });
  const at = (id) => midnight + id * 1000;
  const rows = timeline([message(1), message(2), message(3)], {
    moves: [move(at(0)), move(at(2) - 1)],
  });
  assert.deepEqual(
    rows.map((r) => [r.messages[0].id, r.grouped, r.moves?.length ?? 0]),
    [
      [1, false, 1],
      [2, false, 1],
      [3, true, 0],
    ],
  );
  const photo = (id) => ({
    ...message(id),
    transfer: { file: { image: true, size: 128 }, stage: "completed" },
  });
  const gallery = timeline([1, 2, 3, 4].map(photo), {
    moves: [move(at(3))],
  });
  assert.deepEqual(
    gallery.map((r) => [r.messages.length, r.moves?.length ?? 0]),
    [
      [2, 0],
      [2, 1],
    ],
  );
  assert.equal(
    timeline([message(1)], { moves: [move(at(5))] })[0].moves,
    undefined,
  );
});

test("页外回执和群成员进度不改写当前消息，引用变更只复制受影响的视图", () => {
  const key = "room:test";
  const last = message(50);
  const state = {
    peers: { [key]: { last } },
    selected: key,
    page: { messages: [message(1), message(2)] },
    transfers: [],
    progressByMember: {},
  };
  const receipt = updateMessages(state, key, (m) =>
    m.id === 3 ? { ...m, status: "timeout" } : m,
  );
  assert.equal(receipt.page, state.page);
  assert.equal(receipt.peers, state.peers);
  const change = updateMessages(state, key, (m) =>
    m.id === 1 ? { ...m, recalled: true } : m,
  );
  assert.equal(change.peers, state.peers);
  assert.equal(change.page.messages[1], state.page.messages[1]);
  assert.ok(change.page.messages[0].recalled);
  assert.ok(!state.page.messages[0].recalled);
  const item = {
    uid: "member",
    stage: "transferring",
    done: 128,
    outgoing: true,
  };
  const progress = { ...state, ...updateTransfer(state, key, item) };
  assert.equal(progress.progressByMember.member, item);
  assert.equal(progress.page, state.page);
  assert.equal(progress.peers, state.peers);
  assert.equal(progress.transfers, state.transfers);
});

test("不在最近传输缓存的文件仍能在原消息和会话预览中更新", () => {
  const item = { uid: "older", stage: "transferring", done: 0 };
  const last = { ...message(51), transfer: item };
  const state = {
    peers: { a: { last } },
    selected: "a",
    page: { messages: [last] },
    transfers: [],
    progressByMember: {},
  };
  const next = updateTransfer(state, "a", { ...item, done: 512 });
  assert.equal(next.page.messages[0].transfer.done, 512);
  assert.equal(next.peers.a.last, next.page.messages[0]);
  assert.equal(last.transfer.done, 0);
});

test("相邻的换地址合并成一行，换回原地址时不显示，振屏隔开的各自保留", () => {
  const move = (from, to, at) => ({ from, to, at });
  assert.deepEqual(
    collapseMoves([
      move("192.0.2.4", "192.0.2.6", 1),
      move("192.0.2.6", "198.51.100.9", 2),
      move("198.51.100.9", "192.0.2.6", 3),
    ]),
    [move("192.0.2.4", "192.0.2.6", 3)],
  );
  assert.deepEqual(
    collapseMoves([
      move("192.0.2.6", "198.51.100.9", 1),
      move("198.51.100.9", "192.0.2.6", 2),
    ]),
    [],
  );
  const shake = { at: 2, mine: false };
  assert.deepEqual(
    collapseMoves([
      move("192.0.2.4", "192.0.2.6", 1),
      shake,
      move("192.0.2.6", "192.0.2.7", 3),
    ]),
    [
      move("192.0.2.4", "192.0.2.6", 1),
      shake,
      move("192.0.2.6", "192.0.2.7", 3),
    ],
  );
});
