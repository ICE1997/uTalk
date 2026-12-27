import { test } from "node:test";
import assert from "node:assert/strict";
import { selectInvited, selectUnread } from "../src/app/navigation.ts";

test("导航未读封顶后仍能发现后续群邀请", () => {
  const peers = {
    first: { unread: 99 },
    second: { unread: 8 },
    room: { unread: 0, seat: { state: "invited" } },
  };
  assert.equal(selectUnread({ peers }), 100);
  assert.equal(selectInvited({ peers }), true);
  const more = { ...peers, second: { unread: 20 } };
  assert.equal(selectUnread({ peers: more }), selectUnread({ peers }));
});

test("导航按目录快照更新，读完和接受邀请后角标消失", () => {
  const room = { unread: 2, seat: { state: "invited" } };
  const before = { peers: { room, friend: { unread: 4 } } };
  const after = { peers: { room: { unread: 0, seat: { state: "joined" } } } };
  assert.equal(selectInvited(before), true);
  assert.equal(selectUnread(before), 6);
  assert.equal(selectInvited(after), false);
  assert.equal(selectUnread(after), 0);
  assert.equal(selectUnread(before), 6);
  assert.equal(selectInvited({ peers: {} }), false);
});
