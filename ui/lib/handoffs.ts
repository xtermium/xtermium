/** Handoffs: notes from one AI agent to the next (src/handoff.rs, Handoffs.svelte). */
import type { Session } from "./api";

/** A note as the backend lists it. `name` and `shown` are its title and text with the characters
 *  that don't show written out: what the person reads. */
export type Handoff = {
  id: string;
  title: string;
  text: string;
  dir: string;
  from: string;
  /** Who it's for ("claude"); "" for anyone. */
  to: string;
  reviewed: boolean;
  created: number;
  changed: number;
  name: string;
  shown: string;
};

/** The agents that take a first prompt (src/automation.rs `with_handoff`). */
const TOOLS = ["claude", "codex", "omp"];

/** The tabs a note can go on in: the saved agent sessions, those of whom it's for first, then each
 *  tool with its defaults (`fresh`). All start in the note's folder, from the note. */
export function continueIn(note: Handoff, sessions: Session[], fresh: (tool: string) => Session): Session[] {
  const tool = (s: Session) => (s.kind.type === "agent" ? s.kind.tool : "");
  const mine = (s: Session) => (tool(s) === note.to ? 0 : 1);
  const order = (l: Session[]) => (note.to ? [...l].sort((a, b) => mine(a) - mine(b)) : l);
  const all = [...order(sessions.filter((s) => TOOLS.includes(tool(s)))), ...order(TOOLS.map(fresh))];
  return all.map((s) => ({ ...s, kind: { ...s.kind, dir: note.dir, resume: "", handoff: note.id } }) as Session);
}
