import test from "node:test";
import assert from "node:assert/strict";
import {
  belongsToGroup,
  categories,
  contactGroup,
  directoryContacts,
  groupPath,
} from "../src/features/contacts/contactDirectory.ts";

test("深层部门只展开三级，保留原完整路径与上级筛选", () => {
  const person = { group: " 总部 / 研发 // 平台 / 客户端 " };
  assert.deepEqual(groupPath(person), {
    department: "总部/研发/平台/客户端",
    parts: ["总部", "研发", "平台/客户端"],
  });
  const names = [
    "总部",
    "总部/研发",
    "总部/研发/平台",
    "总部/研发/平台/客户端",
  ];
  assert.deepEqual(
    new Set(categories([person, { ...person }])),
    new Set(names),
  );
  for (const name of names) assert.ok(belongsToGroup(person, name));
  assert.ok(!belongsToGroup(person, "总部/研"));
});

test("更改本地分组时覆盖树中的显示，原部门仍可筛选", () => {
  const person = { group: "总部/研发" };
  const old = groupPath(person);
  const edited = { ...person, details: { category: "项目/组" } };
  assert.deepEqual(groupPath(edited).parts, ["项目/组"]);
  assert.equal(contactGroup(edited), "项目/组");
  assert.ok(belongsToGroup(edited, "项目/组"));
  assert.ok(belongsToGroup(edited, "总部"));
  assert.deepEqual(
    new Set(categories([edited])),
    new Set(["项目/组", "总部", "总部/研发"]),
  );
  const moved = { ...edited, group: "内网通", details: { category: "" } };
  assert.deepEqual(groupPath(moved).parts, ["未分组"]);
  assert.deepEqual(categories([moved]), []);
  assert.deepEqual(old.parts, ["总部", "研发"]);
});

test("原地址只有本地备注时由新地址取代，保留其他设备和离线名片", () => {
  const old = { group: "旧部门", nwt_uid: "a", details: { category: "" } };
  const other = { group: "备注", details: { category: "" } };
  const room = { seat: {}, online: true };
  assert.deepEqual(directoryContacts({ old, other, room }), [old, other]);
  for (const status of [{ online: true }, { remembered: true }]) {
    const current = { group: "新部门", nwt_uid: "a", ...status };
    const rows = directoryContacts({ old, current, other, room });
    assert.deepEqual(rows, [current, other]);
    assert.ok(!categories(rows).includes("旧部门"));
  }
});
