import assert from "node:assert/strict";
import { test } from "node:test";
import type { Session, Store } from "./api.ts";
import { same, takeSaved } from "./store.ts";

const session = (id: string, name: string, more = {}) => ({ id, name, folder: "", ...more }) as unknown as Session;
const store = (sessions: Session[], more = {}) => ({ session: sessions, folder: [], id: "w", ...more }) as unknown as Store;

test("same whatever the order of fields", () => {
  assert.ok(same({ a: 1, b: [{ c: undefined }] }, { b: [{}], a: 1 }));
  assert.ok(!same({ a: 1 }, { a: 1, b: 2 }));
  assert.ok(!same([1, 2], [1]));
  assert.ok(!same([], {}));
  assert.ok(!same(null, {}));
});

test("only the sessions the backend changed are taken", () => {
  const live = [session("a", "one"), session("b", "two ")];
  const [a, sent] = [live[0], store(structuredClone(live))];
  assert.ok(takeSaved(live, sent, store([session("a", "one"), session("b", "two", { modified: 7 })])));
  assert.equal(live[0], a, "the one left alone is the same object: its row isn't drawn again");
  assert.deepEqual(live[1], session("b", "two", { modified: 7 }));
});

test("what changed since the save was sent is kept", () => {
  const sent = store([session("a", "one"), session("b", "two"), session("c", "three")]);
  // Meanwhile: a was renamed, b deleted, c moved up.
  const live = [session("c", "three"), session("a", "renamed")];
  assert.ok(takeSaved(live, sent, store(sent.session.map((s) => ({ ...s, modified: 7 })) as Session[])));
  assert.deepEqual(live, [session("c", "three", { modified: 7 }), session("a", "renamed")]);
});

test("more than sessions changed: the whole store is to be taken", () => {
  const [live, sent] = [[session("a", "one")], store([session("a", "one")])];
  assert.ok(!takeSaved(live, sent, store([session("a", "ONE")], { folder: [{ path: "x" }] })));
  assert.ok(!takeSaved(live, sent, store([])));
  assert.ok(!takeSaved(live, store([session("", "one")]), store([session("n", "one")])), "ids given by the backend");
  assert.deepEqual(live, [session("a", "one")]);
});
