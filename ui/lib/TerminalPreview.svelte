<script lang="ts">
  // A terminal as the settings under it make one (Settings › Terminal): the colours, the font, its
  // size, the line height, the pane's padding, the cursor, and the highlight rules coloured into the
  // lines no program coloured. It stays in view while the settings scroll.
  import { css } from "./api";
  import { app } from "./state.svelte";
  import { schemeOf } from "./schemes";

  const s = $derived(app.settings!);
  /** The theme the page is in, which App.svelte sets. */
  let dark = $state(true);
  $effect(() => {
    const root = document.documentElement;
    const look = () => (dark = root.dataset.theme !== "light");
    look();
    const watch = new MutationObserver(look);
    watch.observe(root, { attributeFilter: ["data-theme"] });
    return () => watch.disconnect();
  });
  const sc = $derived(schemeOf(s.scheme, [...app.schemes, ...s.custom_schemes], dark));

  /** The rules as the page's regular expressions, in order. A leading `(?i)` is a flag here; a rule
   *  written only for Rust's dialect is left out of the preview. */
  const rules = $derived(
    !s.highlight
      ? []
      : s.highlights.flatMap((h) => {
          try {
            const i = h.pattern.startsWith("(?i)");
            return h.pattern ? [{ re: new RegExp(i ? h.pattern.slice(4) : h.pattern, i ? "gi" : "g"), color: h.color }] : [];
          } catch {
            return [];
          }
        }),
  );
  /** `text` in runs of one colour: a rule's where it matches, the first rule's where two do. */
  function painted(text: string) {
    const at: (string | null)[] = Array(text.length).fill(null);
    for (const { re, color } of rules)
      for (const m of text.matchAll(re)) for (let i = m.index; i < m.index + m[0].length; i++) at[i] ??= color;
    const runs: [string, string | null][] = [];
    for (let i = 0; i < text.length; i++) {
      if (runs.length && runs.at(-1)![1] === at[i]) runs.at(-1)![0] += text[i];
      else runs.push([text[i], at[i]]);
    }
    return runs;
  }
  /** What the log says, uncoloured by the program: the rules colour it. */
  const LOG = ["14:02:10 INFO  server ready, listening on 10.0.4.12:8080", "14:02:11 WARN  slow query, 812 ms", "14:02:12 ERROR disk full on /dev/sda1"];
</script>

<div class="term" dir="ltr" aria-hidden="true" style:background={css(sc.bg)} style:color={css(sc.fg)} style:font-family={s.font ? `"${s.font}", var(--mono)` : "var(--mono)"} style:font-size="{s.font_size}px" style:line-height={s.line_height} style:padding="{s.pane_padding}px">
  <div><b style:color={css(sc.ansi[4])}>~/app</b> <b style:color={css(sc.ansi[2])}>$</b> ls</div>
  <div><b style:color={css(sc.ansi[4])}>src</b>{"  "}<b style:color={css(sc.ansi[2])}>run.sh</b>{"  "}<b style:color={css(sc.ansi[1])}>old.tar.gz</b>{"  "}notes.txt</div>
  <div><b style:color={css(sc.ansi[4])}>~/app</b> <b style:color={css(sc.ansi[2])}>$</b> tail -f app.log</div>
  {#each LOG as line (line)}
    <div>{#each painted(line) as [text, color], i (i)}{#if color}<b style:color>{text}</b>{:else}{text}{/if}{/each}</div>
  {/each}
  <div><b style:color={css(sc.ansi[4])}>~/app</b> <b style:color={css(sc.ansi[2])}>$</b> <i class="cursor {s.cursor.toLowerCase()}" class:blink={s.cursor_blink} style:--c={css(sc.cursor)}></i></div>
</div>

<style>
  .term {
    flex: none;
    max-height: 233px;
    overflow: hidden;
    border: 1px solid var(--line);
    border-radius: var(--r-menu);
  }
  /* each line as typed, with its runs of spaces; not the markup's own line breaks between them */
  .term > div {
    white-space: pre;
  }
  /* It stays while what's under it scrolls, where that leaves room for both; the ring hides what
     scrolls by in the gap around it. */
  @media (min-height: 610px) {
    .term {
      position: sticky;
      top: 0;
      z-index: 1;
      /* only over the room above it: the row under it is 8px away, nearer than that room is tall */
      box-shadow: 0 calc(-1 * var(--page-pad, 8px)) 0 rgb(var(--panel-rgb));
    }
  }
  b {
    font-weight: 400;
  }
  .cursor {
    display: inline-block;
    width: 0.6em;
    height: 1.15em;
    vertical-align: text-bottom;
    background: var(--c);
  }
  .cursor.bar {
    width: 2px;
  }
  .cursor.underline {
    height: 2px;
  }
  .blink {
    animation: blink 1.06s steps(1) infinite;
  }
  @keyframes blink {
    50% {
      opacity: 0;
    }
  }
</style>
