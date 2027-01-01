<!-- The two things an arrow back has of its own: how many times its circle may be gone round, and what is done behind that. There is no circle without a number.
     They stand in the settings of the step the arrow leaves, and in a small window where its pill or its line is pressed (RingWindow.svelte). A choice is the
     scheme's at once. (Lists of the browser itself: a menu would lie under the window.) -->
<script lang="ts">
  import Icon from '../Icon.svelte';
  import { t, tn } from '../i18n';
  import { ROUNDS, wayOut, type Arrow } from './graph';
  import type { OpenFlow } from './open.svelte';
  import { ringWords, thenWord } from './say';
  let { f, a, oncut }: { f: OpenFlow; a: Arrow; oncut?: () => void } = $props();
  const uid = $props.id();
  const max = $derived(a.max ?? ROUNDS.first), then = $derived(typeof a.then === 'string' ? a.then : ROUNDS.then), locked = $derived(!!f.locked);
  const TIMES = Array.from({ length: ROUNDS.max - ROUNDS.min + 1 }, (_, i) => i + ROUNDS.min), THEN = ['ask', 'stop', 'go'];
  /** "go on" needs one way out of the circle: with none, or several, nobody has said which */
  const way = $derived(!!f.graph && wayOut(f.graph, a));
  const run = $derived(f.ring(a));
</script>

<div class="fl-ring-f" data-ring-form={a.to}>
  {#if run && f.run?.open}<p class="fl-ring-now" data-ring-now>{ringWords(f, a)}</p>{/if}
  <div class="fl-f"><label for="{uid}-n">{t('fl.ring.most')}</label>
    <select id="{uid}-n" data-ring-max disabled={locked} value={String(max)} onchange={(e) => f.turn(a, { max: Number(e.currentTarget.value) })}>{#each TIMES.includes(max) ? TIMES : [...TIMES, max] as n (n)}<option value={String(n)}>{tn('fl.ring.times', n, { n })}</option>{/each}</select></div>
  <div class="fl-f"><label for="{uid}-t">{t('fl.ring.then')}</label>
    <select id="{uid}-t" data-ring-then disabled={locked} value={then} onchange={(e) => f.turn(a, { then: e.currentTarget.value })}>{#each THEN.includes(then) ? THEN : [...THEN, then] as w (w)}<option value={w} disabled={w === 'go' && !way && then !== 'go'}>{thenWord(w)}</option>{/each}</select>
    {#if !way}<p class="hint" class:warn={then === 'go'} data-ring-no-way>{t('fl.ring.noWay')}</p>{/if}</div>
  <p class="hint">{t('fl.ring.note')}</p>
  {#if !locked}<button type="button" class="ghost fl-row danger" data-ring-cut onclick={() => { f.cut(a); oncut?.(); }}><Icon name="x" /><span>{t('fl.ring.cut')}</span></button>{/if}
</div>

<style>
  .fl-ring-f { display: grid; grid-template-columns: minmax(0, 1fr); gap: 12px; min-width: 0; }
  .fl-ring-f :global(.hint) { margin: 0; font-size: 12px; line-height: 16px; color: var(--fg-3); overflow-wrap: anywhere; } .fl-ring-f :global(.hint.warn) { color: var(--warn-text); }
  .fl-ring-now { margin: 0; font-size: 13px; font-weight: 600; color: var(--accent-text); }
  @media (pointer: coarse) { select { min-height: 44px; font-size: 16px; } }
  .fl-row { padding-inline: 4px; }
</style>
