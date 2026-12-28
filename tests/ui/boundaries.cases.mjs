import test from "node:test";
import assert from "node:assert/strict";
import { violations } from "../support/boundaries.mjs";

test("功能之间只通过公开模块互相引用，共享目录不引用功能", () => {
  assert.deepEqual(violations(), []);
});
