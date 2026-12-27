import test from "node:test";
import assert from "node:assert/strict";
import {
  appendMessage,
  confirmMessage,
  reviseMessage,
} from "../src/stores/session/updates.ts";
import { pageRequests } from "../src/stores/session/paging.ts";
import {
  onlineContacts,
  retainedContacts,
} from "../src/stores/session/presence.ts";
import { peerInfo } from "../src/stores/session/capabilities.ts";

function nativeContact(overrides = {}) {
  return {
    key: "old",
    nwt_uid: "a".repeat(32),
    addr: "192.0.2.10:2425",
    user: "",
    host: "",
    nick: "设计组",
    group: "研发",
    charset: "Gbk",
    client: "内网通",
    clipboard: false,
    online: true,
    discovery_only: true,
    remembered: true,
    unread: 0,
    ...overrides,
  };
}

test("名片升级仅跟随无本地数据的同一设备，旧联系人快照保持不变", () => {
  const old = nativeContact();
  const state = { peers: { old }, selected: old.key };
  const updated = peerInfo(
    nativeContact({ user: "designer", host: "pc", discovery_only: false }),
  );
  const { peers, follow } = onlineContacts(state, "new", updated, {});
  assert.equal(follow, true);
  assert.deepEqual(Object.keys(peers), ["new"]);
  assert.equal(peers.new.user, "designer");
  assert.equal(state.peers.old, old);
});

test("换址不能把旧草稿、历史记录或备注迁给新联系人", () => {
  for (const [local, drafts] of [
    [{ last: { id: 12 } }, {}],
    [{ details: { alias: "别名" } }, {}],
    [{}, { old: { text: "未发出的文字" } }],
  ]) {
    const old = nativeContact(local);
    const next = peerInfo(nativeContact({ addr: "192.0.2.20:2425" }));
    const { peers, follow } = onlineContacts(
      { peers: { old }, selected: "old" },
      "new",
      next,
      drafts,
    );
    assert.equal(follow, false);
    assert.equal(peers.old.online, false);
    assert.equal(peers.old.remembered, false);
    assert.equal(peers.old.details, old.details);
    assert.equal(peers.old.last, old.last);
    assert.equal(peers.new.details, undefined);
    assert.equal(peers.new.last, undefined);
    assert.equal(peers.new.online, true);
  }
});

test("同一地址的另一台设备上线时关闭旧设备收发能力", () => {
  const old = nativeContact({ native_chat: true, native_file_port: 3691 });
  const other = peerInfo(nativeContact({ nwt_uid: "b".repeat(32) }));
  const { peers, follow } = onlineContacts(
    { peers: { old }, selected: "old" },
    "new",
    other,
    {},
  );
  assert.equal(follow, false);
  assert.equal(peers.old.online, false);
  assert.equal(peers.old.native_chat, false);
  assert.equal(peers.old.native_file_port, null);
  assert.equal(peers.old.remembered, true);
  assert.equal(peers.new.online, true);
  assert.equal(old.online, true);
});

test("断开后保留有草稿的临时联系人，移除无记录的临时联系人", () => {
  const pending = nativeContact({ key: "pending", remembered: false });
  const empty = nativeContact({ key: "empty", remembered: false });
  const stored = nativeContact({ key: "stored" });
  const retained = retainedContacts(
    { pending, empty, stored },
    { pending: { text: "尚未发送" } },
  );
  assert.deepEqual(Object.keys(retained), ["pending", "stored"]);
  assert.ok(Object.values(retained).every((contact) => !contact.online));
  assert.equal(pending.online, true);
});

test("搜索、定位和翻页共享请求次序，断开后迟到结果失效", () => {
  const requests = pageRequests();
  const search = requests.begin();
  const locate = requests.begin();
  assert.equal(search(), false);
  assert.equal(locate(), true);
  requests.invalidate();
  assert.equal(locate(), false);
  const latest = requests.begin();
  assert.equal(search(), false);
  assert.equal(locate(), false);
  assert.equal(latest(), true);
});

function sessionWith(...messages) {
  return {
    selected: "old",
    peers: { old: nativeContact({ last: messages.at(-1) }) },
    page: { messages, more: false },
    query: "",
    anchor: 0,
    progressByMember: {},
    transfers: [],
    log: [],
  };
}

test("同一经典版文档的连续分段只产生一次未读，首条未读保持不变", () => {
  let state = sessionWith();
  for (const [id, document_id] of [
    [1, "doc-a"],
    [2, "doc-a"],
    [3, "doc-b"],
  ]) {
    const patch = appendMessage(state, state.peers.old, {
      id,
      document_id,
      text: "正文",
      packet: String(id),
      status: null,
    });
    state = { ...state, ...patch };
  }
  assert.equal(state.peers.old.unread, 2);
  assert.equal(state.peers.old.first_unread, 1);
  assert.equal(state.page.messages.length, 3);
});

test("迟到的回执更新对应气泡，不改同会话更新的摘要", () => {
  const first = { id: 1, status: "pending" };
  const latest = { id: 2, status: "pending" };
  const state = sessionWith(first, latest);
  const patch = confirmMessage(state, state.peers.old, first.id, true);
  assert.equal(patch.peers, state.peers);
  assert.equal(patch.page.messages[0].status, "delivered");
  assert.equal(patch.page.messages[1], latest);
  assert.equal(first.status, "pending");
});

test("撤回群附件只清除对应进度和引用，其他传输不受影响", () => {
  const card = {
    id: 1,
    details: { deliveries: [{ uid: "mine", status: "pending" }] },
  };
  const reply = { id: 2, quote: { target: 1 } };
  const state = sessionWith(card, reply);
  state.progressByMember = { mine: { uid: "mine" }, other: { uid: "other" } };
  state.transfers = [{ id: 1 }, { id: 3 }];
  const patch = reviseMessage(state, "old", { ...card, recalled: true });
  assert.equal(patch.lastRecall, 1);
  assert.equal(patch.page.messages[1].quote.target, null);
  assert.deepEqual(Object.keys(patch.progressByMember), ["other"]);
  assert.deepEqual(patch.transfers, [{ id: 3 }]);
  assert.equal(state.progressByMember.mine.uid, "mine");
  assert.equal(reply.quote.target, 1);
});
