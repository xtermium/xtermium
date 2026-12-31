// Which tabs leave the window together, and how a website's view makes room for a toast.
import assert from "node:assert/strict";
import { test } from "node:test";
import { above, detachable, together } from "./shell.ts";

test("an editor tab can't move to a window of its own", () => {
  assert.equal(detachable({ type: "file", path: "" }), false);
  for (const type of ["rdp", "files", "ssh"]) assert.equal(detachable({ type } as never), true);
});

test("an editor moves with the tab its file is read over, and unsaved it keeps both", () => {
  type T = { name: string; unsaved?: boolean; on?: T };
  const ssh: T = { name: "ssh" };
  const edit: T = { name: "edit", on: ssh };
  const other: T = { name: "other" };
  const all = [ssh, edit, other];
  const via = (t: T) => t.on;
  assert.deepEqual(together([ssh], all, via), { go: [edit, ssh], kept: undefined });
  assert.deepEqual(together([edit], all, via), { go: [ssh, edit], kept: undefined });
  edit.unsaved = true;
  assert.deepEqual(together([ssh, other], all, via), { go: [other], kept: edit });
});

test("a website's view ends above the toasts over it", () => {
  const area = { left: 0, top: 0, right: 100, bottom: 100 };
  const toast = (left: number, top: number) => ({ left, top, right: left + 20, bottom: top + 10 });
  assert.equal(above(area, []), 100);
  assert.equal(above(area, [toast(40, 85), toast(40, 70)]), 70);
  assert.equal(above(area, [toast(200, 70), toast(40, 120)]), 100);
});
