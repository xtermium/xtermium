import assert from "node:assert/strict";
import { test } from "node:test";
import type { Session } from "./api.ts";
import { continueIn, type Handoff } from "./handoffs.ts";

const agent = (name: string, tool: string, more = {}) =>
  ({ id: name, name, kind: { type: "agent", tool, dir: "/other", model: "", mode: "", mcp_off: [], ...more } }) as unknown as Session;
const note = { id: "n1", title: "Review", dir: "/work/site", to: "claude" } as Handoff;
const fresh = (tool: string) => agent(tool, tool);
const kinds = (l: Session[]) => l.map((s) => s.kind as Session["kind"] & { type: "agent" });

test("a note goes on in the sessions of whom it's for, then the others, then each tool's own", () => {
  const saved = [agent("A", "codex"), agent("B", "claude", { model: "opus", mode: "auto", mcp_off: ["x"], resume: "old" }), agent("C", "custom"), { name: "db1", kind: { type: "ssh" } } as unknown as Session];
  const list = continueIn(note, saved, fresh);
  assert.deepEqual(list.map((s) => s.name), ["B", "A", "claude", "codex", "omp"]);
  assert.ok(kinds(list).every((k) => k.dir === "/work/site" && k.handoff === "n1" && !k.resume));
  const b = kinds(list)[0];
  assert.deepEqual([b.model, b.mode, b.mcp_off], ["opus", "auto", ["x"]]);
  assert.equal(kinds(saved)[1].resume, "old", "the saved session stays as it is");
  assert.deepEqual(continueIn({ ...note, to: "" }, saved, fresh).map((s) => s.name), ["A", "B", "claude", "codex", "omp"], "for anyone: as they're saved");
});
