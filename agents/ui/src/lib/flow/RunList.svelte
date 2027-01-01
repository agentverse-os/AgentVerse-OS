<!-- The runs of a workflow, the newest first: in the panel, under the strip of a phone (`limit` of them and a row to all), on a page of their own. A row says the
     state, when it came to it, and under that — the step, who started it, the time, the money; of a skipped one why. The words wrap and are never cut. Nothing is
     behind a skipped run. -->
<script lang="ts">
  import Icon from '../Icon.svelte';
  import { t } from '../i18n';
  import type { Run } from '../flowsLite';
  import { clock } from '../talks';
  import { flows, type OpenFlow } from './open.svelte';
  import { at, cost, dotOf, howWords, runWords, span, stepWords } from './say';
  /** `mark` — the run on the cards beside the list is marked in it; a page that shows no run marks none */
  let { f, limit, onrun, onall, mark = true }: { f: OpenFlow; limit?: number; onrun: (n: number) => void; onall?: () => void; mark?: boolean } = $props();
  const many = $derived(limit);
  $effect(() => f.watchRuns(many));
  /** (a number the service would send twice is one row: two equal keys bring the app down) */
  const list = $derived.by((): Run[] => { const n = many, seen = new Set<number>(), l = (f.runs.value ?? []).filter((r) => !seen.has(r.n) && !!seen.add(r.n)); return n ? l.slice(0, n) : l; });
  /** "Ask me · by the schedule · 19 min · ≈ $0.43", "Run the tests: the provider's limit · by the schedule"; of a skipped one — the reason
  alone */
  const more = (r: Run): string => { const s = flows.worked(r); return r.state === 'skipped' ? runWords(r, f.ws).more : [stepWords(r), howWords(r), r.state === 'working' ? clock(s) : s >= 1 ? span(s) : '', cost(r)].filter(Boolean).join(' · '); };
  const all = $derived(Math.max(f.row?.runs ?? 0, list[0]?.n ?? 0)), shown = $derived(mark ? f.run?.n : undefined);
</script>

{#snippet inside(r: Run)}
  {@const w = runWords(r, f.ws)}
  <span class="fl-mark" data-tone={w.tone}>{#if w.tone === 'pause'}<Icon name="pause" size="s" />{:else}<i class="dot {dotOf(w.tone)}"></i>{/if}</span>
  <span class="fl-nm"><b>{t('fl.run', { n: r.n })}</b>{#if w.word}{' · '}<span class="fl-st" data-tone={w.tone}>{w.word}</span>{/if}</span>
  <span class="fl-at">{at(r.since)}</span>
  <span class="fl-more">{more(r)}</span>
{/snippet}

<div class="fl-runs" data-flow-runs>
  {#if f.runs.err}<div class="load-warning" role="alert"><span>{t('fl.o.failed', { why: f.runs.err })}</span><button class="sm" onclick={() => f.again()}>{t('common.retry')}</button></div>{/if}
  {#if !f.runs.value}{#if !f.runs.err}<p class="fl-quiet" role="status">{t('common.loading')}</p>{/if}
  {:else if !list.length}<p class="fl-quiet">{t('fl.rl.none')}</p>
  {:else}
    <ul>
      {#each list as r (r.n)}
        <li>
          {#if r.state === 'skipped'}<div class="fl-run" data-run={r.n}>{@render inside(r)}</div>
          <!-- (a web request in line: there is nothing of it to be seen yet, but it can be taken out) -->
          {:else if r.state === 'queued'}<div class="fl-run fl-line" data-run={r.n}>{@render inside(r)}<button class="sm ghost" data-unline disabled={!!f.busy} onclick={() => void f.stop(r.n)}>{t('fl.rl.unline')}</button></div>
          {:else}<button class="fl-run ghost" class:fl-shown={r.n === shown} aria-current={r.n === shown ? 'true' : undefined} data-run={r.n} onclick={() => onrun(r.n)}>{@render inside(r)}</button>{/if}
        </li>
      {/each}
    </ul>
    {#if onall}<button class="ghost fl-all" data-runs-all onclick={onall}><span>{t('fl.runsAll')}</span><span class="fl-n">{all}</span><Icon name="chevR" size="s" /></button>{/if}
    {#if !many}<p class="fl-quiet fl-kept">{t('fl.rl.kept')}</p>{/if}
  {/if}
</div>

<style>
  .fl-runs { display: grid; grid-template-columns: minmax(0, 1fr); gap: 2px; align-content: start; min-width: 0; }
  ul { display: grid; grid-template-columns: minmax(0, 1fr); gap: 2px; margin: 0; padding: 0; list-style: none; }
  .fl-line > button { grid-column: 2 / -1; justify-self: start; margin: 2px 0 0 -8px; }
  .fl-run { display: grid; grid-template-columns: 14px minmax(0, 1fr) auto; gap: 0 8px; align-items: center; width: 100%; height: auto; min-height: 48px; padding: 6px 10px; border: 1px solid transparent; border-radius: var(--r-2); font-size: 13px; font-weight: 400; line-height: 18px; text-align: left; white-space: normal; color: var(--fg-1); }
  .fl-mark { display: grid; place-items: center; height: 18px; }
  .fl-mark[data-tone="pause"] { color: var(--warn-text); }
  .fl-nm { min-width: 0; overflow-wrap: anywhere; } .fl-nm b { font-weight: 600; }
  .fl-at { align-self: start; font-size: 12px; color: var(--fg-3); white-space: nowrap; font-variant-numeric: tabular-nums; }
  .fl-more { grid-column: 2 / 4; font-size: 12px; line-height: 16px; color: var(--fg-3); overflow-wrap: anywhere; }
  .fl-st { color: var(--fg-2); }
  .fl-st[data-tone="work"] { color: var(--accent-text); } .fl-st:is([data-tone="wait"], [data-tone="pause"]) { color: var(--warn-text); } .fl-st[data-tone="done"] { color: var(--ok-text); } .fl-st[data-tone="fail"] { color: var(--bad-text); }
  /* (a class of our own: the terminal scheme turns a chosen button inverse, and the colours of the states would be lost on it) */
  .fl-runs .fl-run.fl-shown { background: var(--accent-soft); color: var(--fg-1); }
  .fl-all { justify-content: flex-start; gap: 8px; width: 100%; height: auto; min-height: 44px; padding: 6px 10px 6px 32px; font-size: 13px; font-weight: 400; text-align: left; }
  .fl-all .fl-n { margin-left: auto; font-size: 12px; color: var(--fg-3); font-variant-numeric: tabular-nums; }
  .fl-quiet { margin: 0; padding: 6px 10px; font-size: 12.5px; line-height: 1.45; color: var(--fg-3); }
</style>
