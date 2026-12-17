// What AI assistants and scripts are doing right now, by tab, so whoever sits here sees it
// (src/automation.rs `Shown` tells, AgentHand.svelte and the tab strip draw it). What they type
// shows where it lands; here is only who, what kind of thing, and where their pointer is.
import { listen } from "@tauri-apps/api/event";
import { AGENT_DOES } from "./api";
import { _, N_ } from "./i18n.svelte";
import { toast, wins } from "./state.svelte";

export type AgentWork = {
  who: string;
  tool: string;
  /** The call is still running. */
  busy: boolean;
  /** It types: shown a little longer than the moment it takes. */
  typing: boolean;
  /** Its pointer: a cell of a terminal, a pixel of a desktop. */
  x?: number;
  y?: number;
  clicks: { x: number; y: number; button: string; at: number }[];
};
type Act = { n: number; who: string; tool: string; tabs: number[]; busy: boolean; acts: boolean; ok: boolean; x?: number; y?: number; to_x?: number; to_y?: number; button?: string; note?: string };

/** Looking is told of too, as less: what reads (the tools that act are api.ts `AGENT_DOES`). */
const LOOKS: Record<string, string> = { read: N_("Reading"), wait_for: N_("Waiting for output"), screenshot: N_("Looking"), web_read: N_("Reading the page"), files: N_("Looking at files") };
export const agentDoes = (tool: string) => _(LOOKS[tool] ?? AGENT_DOES[tool] ?? tool);

/** By tab id. One that has done nothing for a while is gone from here. */
export const agents: Record<number, AgentWork> = $state({});
/** How long a tab goes on showing who worked in it, and how long typing shows, in ms. */
const STAYS = 4000;
const TYPES = 1200;
const TYPING = new Set(["type", "key", "run", "web_fill", "file_write"]);
/** The last call of each tab: its end takes the sign down, unless another came meanwhile. */
const last: Record<number, number> = {};

listen<Act>("agent-acts", ({ payload: p }) => {
  if (p.note && wins.leads) toast(_("{who}: {text}", { who: p.who, text: p.note }));
  // What isn't in a tab (a saved session, another workspace) is said in words, once it's done.
  else if (!p.busy && p.ok && p.acts && !p.tabs.length && wins.leads) toast(_("{who}: {does}", { who: p.who, does: agentDoes(p.tool) }));
  for (const tab of p.tabs) {
    if (p.busy) {
      last[tab] = p.n;
      const was = agents[tab];
      const [x, y] = [p.x ?? was?.x, p.y ?? was?.y];
      const click = ["click", "drag"].includes(p.tool) && p.x !== undefined && p.y !== undefined ? [{ x: p.x, y: p.y, button: p.button ?? "left", at: p.n }] : [];
      agents[tab] = { who: p.who, tool: p.tool, busy: true, typing: TYPING.has(p.tool), x, y, clicks: [...(was?.clicks ?? []).slice(-2), ...click] };
      // A drag's other end, once the hand is at its start.
      if (p.to_x !== undefined) setTimeout(() => agents[tab] && Object.assign(agents[tab], { x: p.to_x, y: p.to_y }), 250);
      setTimeout(() => last[tab] === p.n && agents[tab] && (agents[tab].typing = false), TYPES);
      continue;
    }
    // Opened by it: nothing said so when the call began.
    if (!agents[tab]) [last[tab], agents[tab]] = [p.n, { who: p.who, tool: p.tool, busy: false, typing: false, clicks: [] }];
    if (last[tab] !== p.n) continue;
    agents[tab].busy = false;
    setTimeout(() => last[tab] === p.n && delete agents[tab], STAYS);
  }
});
