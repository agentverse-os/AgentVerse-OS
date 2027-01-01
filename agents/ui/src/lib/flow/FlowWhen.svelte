<!-- When a workflow starts by itself: by hand — only the words; by a schedule — the switch, and beside it how often and when next, or "Turn on", or why it is on and
     will not start. It stands in the head of the canvas, in whatever room the others leave (its words go under 860 px of the head), and, `narrow`, on the second
     line of the phone's page: there the next start alone; it wraps. -->
<script lang="ts">
  import { t } from '../i18n';
  import type { FlowRow } from '../flowsLite';
  import type { OpenFlow } from './open.svelte';
  import { day, nextStarts, startWords } from './say';
  /** `beside` — words that stand next to it: a reason that is said there already is not said here again */
  let { f, narrow = false, beside = '' }: { f: OpenFlow; narrow?: boolean; beside?: string } = $props();
  const uid = $props.id();
  /** the workflow with the start that is on the screen: the service has it a moment later (and has heard nothing of another event yet) */
  const row = $derived.by((): FlowRow | null => {
    const r = f.row, s = f.graph?.steps.find((x) => x.kind === 'start'); if (!r || !s) return r;
    const how = (s.how as FlowRow['start']['how']) ?? 'manual', cron = typeof s.cron === 'string' ? s.cron : '', event = how === 'event' && typeof s.on === 'string' ? s.on : ''; if (how === r.start.how && (how !== 'schedule' || cron === r.start.cron) && (how !== 'event' || event === r.start.on)) return r;
    return { ...r, start: { how, cron, on: event, gap: typeof s.gap === 'number' ? s.gap : 10, heard: null }, next_at: how === 'schedule' ? nextStarts(cron, 1)?.[0] ?? null : null };
  });
  const says = $derived.by(() => { const r = row, g = f.graph, short = narrow, near = beside && f.block?.ws ? t('fl.on.wsStopped', { workspace: f.ws }) : beside; if (!r) return { words: '', held: false }; const w = startWords(r, g); if (w.held && near && w.words.endsWith(near)) return { ...w, words: w.words.slice(0, -near.length).replace(/[:\s]+$/, '') }; return short && !w.held && r.enabled && r.start.how !== 'manual' && r.next_at ? { ...w, words: day(r.next_at) } : w; });
  const hand = $derived(!row || row.start.how === 'manual'), on = $derived(!!row?.enabled);
  const turn = (v: boolean) => f.patch({ enabled: v });
</script>

{#if row}
  <div class="fl-when" class:fl-narrow={narrow} class:fl-tight={!narrow} data-flow-when={hand ? 'hand' : on ? (says.held ? 'held' : 'on') : 'off'}>
    {#if !hand && !narrow}{@render lever()}{:else if !narrow}<i></i>{/if}
    <span class="fl-w" class:fl-held={says.held} id="{uid}-w" title={says.words}>{says.words}</span>
    <!-- (in the head it may be out of sight, and the switch does the same: the keys go to that) -->
    {#if !hand && !on}<button class="sm" data-turn tabindex={narrow ? undefined : -1} onclick={() => turn(true)}>{t('fl.on.turn')}</button>{/if}
    {#if !hand && narrow}{@render lever()}{/if}
  </div>
{/if}
{#snippet lever()}<span class="fl-lv" class:fl-stuck={says.held} title={narrow ? undefined : says.words}><button type="button" class="switch" class:on role="switch" aria-checked={on} aria-label={t(row?.start.how === 'schedule' ? 'fl.on.switch' : 'fl.on.switchEvent')} aria-describedby={says.held ? `${uid}-w` : undefined} disabled={!!f.gone} onclick={() => turn(!on)}></button></span>{/snippet}

<style>
  .fl-when { display: flex; align-items: center; gap: 8px; min-width: 36px; font-size: 12.5px; line-height: 16px; color: var(--fg-3); }
  /* In the head what has no room goes whole, it is never cut in the middle: it falls to a second line, and that one is not seen. First "Turn on" — the switch does
     the same —, then the words; the switch never: in a box that shrank the run's pill lay over it. */
  .fl-tight { --row: 28px; flex-wrap: wrap; align-content: flex-start; gap: 16px 8px; height: var(--row); overflow: clip; overflow-clip-margin: 6px; }
  .fl-lv { display: flex; align-items: center; justify-content: center; flex: none; min-width: 36px; height: var(--row, auto); }
  /* (on, and it will not start: that is seen on the switch itself, however little room there is for the words) */
  .fl-lv.fl-stuck { --accent: var(--warn); }
  .fl-w { min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .fl-tight:not([data-flow-when="off"]) > .fl-w { flex: 1 1 0; min-width: 88px; max-width: max-content; }
  /* (by hand there is no switch, and "start…" says nothing: read whole or not there — after an empty first item, for the first of a line never leaves it) */
  .fl-tight[data-flow-when="hand"] { min-width: 0; } .fl-tight[data-flow-when="hand"] > i { flex: none; width: 0; height: var(--row); margin-right: -8px; } .fl-tight[data-flow-when="hand"] > .fl-w { flex: 0 0 auto; }
  .fl-w.fl-held { color: var(--warn-text); }
  .fl-when > button { flex: none; }
  .fl-narrow { flex: 1 1 auto; }
  /* (the line of a phone grows with the words, so why it will not start is read to its end; the one of the Fold is of one height: two lines) */
  .fl-narrow > .fl-w { flex: 1 1 auto; display: -webkit-box; -webkit-box-orient: vertical; -webkit-line-clamp: 2; line-clamp: 2; margin-block: 6px; white-space: normal; overflow-wrap: anywhere; }
  @media (max-width: 599px) { .fl-narrow > .fl-w.fl-held { -webkit-line-clamp: 6; line-clamp: 6; } }
  @media (pointer: coarse) {
    .fl-lv { min-width: 44px; } .fl-tight { --row: 44px; }
    .fl-when > button:not(.switch) { position: relative; height: 30px; min-height: 30px !important; } .fl-when > button:not(.switch)::after { content: ''; position: absolute; inset: -7px 0; }
  }
  @container flhead (max-width: 859px) { .fl-when:not(.fl-narrow) > .fl-w { display: none; } }
</style>
