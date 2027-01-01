<!-- Where a bot's worker stands (`workers_progress` of "bot context"): its plan — "plan 3/5", "(partial)" for a part of one, "plan
     not read" when the part of the journal read has none, "no plan" only when the engine has given none —, the step it is at in its
     own words ("now: '…' (the worker's words)", else the next one), a turn cut off with its process, its tool calls in the turn ("12
     calls this turn"; counted from the journal's tail — "since 14:05"), when the turn began ("since 14:05") or its span, and —
     `last` — its last line in its own words. On "Work" under a worker's facts and in the strip of its conversation. A step and a
     line are the worker's words: text, one line within their limits. `alive` — whether its record says its process runs: a turn the
     last read said goes on is over once it does not (the tree comes at every frame, the context is read again after its gap). The
     step in progress is "now" only while the turn goes on in a live process; a worker that is not at work — stopped, at its limit,
     its turn over or cut off — 'stopped at: "…"'. -->
<script lang="ts">
  import { stepOf, sinceTail, type WorkerProgress } from './botProgress';
  import { when } from './state.svelte';
  import { around } from './botPanel';
  import { t, tn } from './i18n';
  let { p, alive = true, wide = false }: { p: WorkerProgress; alive?: boolean; wide?: boolean } = $props();
  const open = $derived(p.open && alive);
  const plan = $derived(p.plan ? t(p.plan.partial ? 'wp.planPart' : 'wp.plan', { done: p.plan.done, total: p.plan.total }) : t(p.unread ? 'wp.unread' : 'wp.none'));
  const step = $derived(p.plan ? stepOf(p.plan) : null);
  const stepWord = $derived(!step ? null : step.word === 'now' && !open ? 'stopped' : step.word);
  const stepWords = $derived(stepWord ? around(stepWord === 'now' ? 'wp.now' : stepWord === 'stopped' ? 'wp.stoppedAt' : 'wp.next', {}) : null);
  const tail = $derived(sinceTail(p));
  // (the adapter says the turn's count is the tail's — "this turn: 9 calls (since 11:20 — not read before that)", by `turn_at`)
  const calls = $derived(p.callsTurn == null ? '' : p.fromTail ? tn('wp.callsTail', p.callsTurn, { at: when(p.turnAt) }) : tail ? tn('wp.callsSince', p.callsTurn, { at: when(p.since) }) : tn(open ? 'wp.calls' : 'wp.callsLast', p.callsTurn));
  // (counted from the tail: the calls say since when — the turn's start would say it twice; a turn cut off has no end)
  const time = $derived(p.fromTail || tail || p.cut || p.turnAt == null ? '' : open ? t('wp.since', { at: when(p.turnAt) }) : p.turnEnd != null ? t('wp.span', { from: when(p.turnAt), to: when(p.turnEnd) }) : '');
  const lastWords = $derived(around('wp.last', {}));
</script>

<span class="wprog" class:wide data-worker-progress={p.worker} data-open={open ? 'true' : 'false'}>
  <span class="f" data-prog={p.plan ? 'plan' : p.unread ? 'unread' : 'none'}>{plan}</span>
  {#if step && stepWords}<span class="f" data-prog={stepWord}>{stepWords[0]}<span class="own" data-prog-step>{step.text}</span>{stepWords[1]}</span>{/if}
  {#if p.cut}<span class="f cut" data-prog="cut">{t('wp.cut')}</span>{/if}
  {#if calls}<span class="f" data-prog="calls">{calls}</span>{/if}
  {#if time}<span class="f" data-prog="time">{time}</span>{/if}
</span>
{#if p.last}<span class="wlast" class:wide data-prog="last">{lastWords[0]}<span class="own">{p.last}</span>{lastWords[1]}</span>{/if}

<style>
  /* where the worker stands, a sentence that wraps as text does, a dot between two parts (the facts' way) */
  .wprog, .wlast { display: block; min-width: 0; font-size: 11.5px; line-height: 1.45; color: var(--fg-3); overflow-wrap: anywhere; }
  .wide { font-size: 12px; }
  .f + .f::before { content: '\00a0· '; color: var(--fg-3); }
  .f[data-prog="plan"] { color: var(--fg-2); }
  /* the worker's own words: its colour of text, never markup */
  .own { color: var(--fg-2); }
  .cut { color: var(--warn-text, var(--warn)); }
</style>
