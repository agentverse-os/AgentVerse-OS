<!-- A scheme in small: its cards as squares in the colours of their kinds, joined by lines. On the tiles of a new workflow: what an example is made of, before it is chosen. -->
<script module lang="ts">
  /** the colour of a kind: on the strip, in the chooser, here */
  export const TINT: Record<string, string> = { start: '--info', agent: '--codex', bot: '--accent', condition: '--warn', ask: '--accent-2', send: '--ok' };
</script>

<script lang="ts">
  import { arrange, CARD_W, GAP_X } from './arrange';
  import { forth, keyOf, type Graph } from './graph';
  let { graph }: { graph: Graph } = $props();
  /** a square, from one to the next across and down */
  const A = 11, DX = 20, DY = 16;
  const at = $derived.by(() => {
    // (the places of the canvas: a column is a column; what stands above the axis and below it is one row up and one down)
    const p = arrange(graph, () => 100).at, rows = [...new Set([...p.values()].map((q) => q.y))].sort((a, b) => a - b); return new Map([...p].map(([id, q]) => [id, { x: Math.round(q.x / (CARD_W + GAP_X)) * DX, y: rows.indexOf(q.y) * (DY / 2) }]));
  });
  const w = $derived(Math.max(...[...at.values()].map((p) => p.x)) + A), h = $derived(Math.max(...[...at.values()].map((p) => p.y)) + A);
</script>

<svg class="fl-mini" width={w + 2} height={h + 2} viewBox="-1 -1 {w + 2} {h + 2}" aria-hidden="true">
  {#each forth(graph).arrows as a (keyOf(a))}{@const p = at.get(a.from)}{@const q = at.get(a.to)}{#if p && q}<path d="M{p.x + A},{p.y + A / 2} C{p.x + A + 5},{p.y + A / 2} {q.x - 5},{q.y + A / 2} {q.x},{q.y + A / 2}" />{/if}{/each}
  {#each graph.steps as s (s.id)}{@const p = at.get(s.id)}{#if p}<rect x={p.x} y={p.y} width={A} height={A} rx="3" style:--k="var({TINT[s.kind] ?? '--fg-3'})" />{/if}{/each}
</svg>

<style>
  .fl-mini { display: block; flex: none; overflow: visible; } path { fill: none; stroke: var(--fg-3); stroke-width: 1.5; } rect { fill: color-mix(in srgb, var(--k) 45%, var(--bg-2)); stroke: var(--k); stroke-width: 1.2; }
</style>
