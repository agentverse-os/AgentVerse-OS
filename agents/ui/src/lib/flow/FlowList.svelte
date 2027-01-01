<!-- The list of the workflows: what waits for the owner first, then what works, then what fell, then the rest as they were changed (`flows.rows`). A row says how
     the last run stands and when the next one begins; one that is on and will not start says why in that place. No search and no buttons in a row. -->
<script module lang="ts">
  /** where the list was left: Back out of a workflow finds its row where it was */
  let left = 0;
</script>

<script lang="ts">
  import type { Snippet } from 'svelte';
  import Icon from '../Icon.svelte';
  import { t } from '../i18n';
  import { ui } from '../state.svelte';
  import type { FlowRow } from '../flowsLite';
  import { flows } from './open.svelte';
  import { nav } from './nav.svelte';
  import { at, dotOf, problemWords, runWords, startWords } from './say';
  let { head }: { head: Snippet } = $props();
  $effect(() => flows.watch());
  const list = $derived(flows.list);
  let body = $state<HTMLElement | null>(null), put = false;
  $effect(() => { const n = flows.rows.length, b = body; if (n && b && !put) { put = true; b.scrollTop = left; } });
  /** when it begins next — or, of one that is on and will not begin, what is missing. One whose record does not read says so and nothing else: its schedule, and it may be its workspace too, are not known */
  function whenOf(r: FlowRow): { words: string; held: boolean } { const w = startWords(r), p = r.problems.find((x) => x.code === 'unreadable') ?? (w.held ? r.problems.find((x) => x.holds) : null); return p ? { words: problemWords(p, null, r.workspace), held: true } : w; }
  /** Under a finger a row that says "waits for you" or "failed" leads to that at once: the run, at its question or at the step that fell — with the workflow and this
   *  list on the way back, as from a notification. (With a mouse the canvas shows an open run by itself.) */
  function open(r: FlowRow) { const l = r.last; if (ui.coarse && l && (l.state === 'waiting' || l.state === 'failed')) nav.jump({ flow: r.id, run: l.n }); else nav.to({ flow: r.id }); }
</script>

<main class="main flows-main" data-flow-page="list">
  <div class="top rt-top in-bots">{@render head()}<span class="sp"></span><button class="icon primary new-flow" aria-label={t('fl.new')} title={t('fl.new')} onclick={() => nav.to({ flow: null, fresh: true })}><Icon name="plus" /></button></div>
  <div class="content page" bind:this={body} onscroll={() => { left = body?.scrollTop ?? 0; }}>
    {#if list.err}<div class="load-warning fl-w" role="alert"><span>{t(list.value ? 'fl.list.old' : 'fl.list.failed', { why: list.err })}</span><button class="sm" disabled={list.loading} onclick={() => flows.reload()}>{t('common.retry')}</button></div>
    {:else if !list.value}<p class="muted sm fl-w" role="status">{t('common.loading')}</p>
    {:else if !flows.rows.length}
      <div class="empty fl-w"><span class="ic"><Icon name="fork" size="l" /></span><b>{t('fl.list.none')}</b><span>{t('fl.list.noneText')}</span><button class="primary" data-flow-first onclick={() => nav.to({ flow: null, fresh: true })}>{t('fl.list.pick')}</button></div>
    {/if}
    {#if flows.rows.length}
      <div class="rt-list fl-w">
        {#each flows.rows as r (r.id)}
          {@const last = r.last ? runWords(r.last, r.workspace) : null}
          {@const when = whenOf(r)}
          <button class="rt-item fl-item" data-flow={r.id} data-tone={last?.tone ?? 'rest'} onclick={() => open(r)}>
            <span class="fl-mk" aria-hidden="true">{#if last?.tone === 'pause'}<Icon name="pause" size="s" />{:else}<i class="dot {last ? dotOf(last.tone) : ''}"></i>{/if}</span>
            <span class="nm">{r.name}</span>
            <span class="st">{last ? [last.word, r.last!.open ? '' : at(r.last!.since)].filter(Boolean).join(' · ') : t('fl.list.never')}</span>
            <span class="sub" class:held={when.held}>{[r.workspace, when.words].filter(Boolean).join(' · ')}</span>
          </button>
        {/each}
      </div>
    {/if}
  </div>
</main>

<style>
  .content.page > .fl-w { max-width: 880px; }
  .new-flow { flex: none; } @media (max-width: 599px) { .top > .sp { display: none; } }
  .fl-item { min-height: 60px; grid-template-columns: 14px minmax(0, 1fr) auto; }
  .fl-mk { display: grid; place-items: center; color: var(--warn-text); }
  .fl-item .st { max-width: 46vw; overflow: hidden; text-overflow: ellipsis; }
  .fl-item[data-tone="work"] .st { color: var(--accent-text); } .fl-item:is([data-tone="wait"], [data-tone="pause"]) .st { color: var(--warn-text); } .fl-item[data-tone="fail"] .st { color: var(--bad-text); }
  /* (why it will not start is read whole: two lines, no more) */
  .fl-item .sub.held { color: var(--warn-text); white-space: normal; display: -webkit-box; -webkit-box-orient: vertical; -webkit-line-clamp: 2; line-clamp: 2; overflow-wrap: anywhere; }
  .empty .primary { margin-top: 10px; } .empty > span:not(.ic) { max-width: 46ch; }
</style>
