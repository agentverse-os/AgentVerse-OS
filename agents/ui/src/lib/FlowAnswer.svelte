<script module lang="ts">
  /** What was written for "Send back…", by the question it answers: the panel is closed, the phone unfolded, another section opened — the words are still
  there. */
  const remarks = new Map<string, string>();
  /** …and the one whose field is unfolded: a phone unfolded in the middle of a remark has it before the owner again */
  let unfolded = '';
  const keep = (key: string, v: string) => { remarks.delete(key); if (v) remarks.set(key, v); if (remarks.size > 50) remarks.delete(remarks.keys().next().value!); };
</script>

<!-- The owner's answer to a step: a button for each word of `can` this build knows, in one order, the first is the main one — but for "Yes" and "No": the page has
     no opinion of its own on what the agent could not tell, so neither is brighter than the other and "Ask again" stands before them; "Send back…" unfolds its
     remark; "Stop" — or "Close the run" of one that fell — is last and asks. In the panel and on the page of a run (flow/StepRun.svelte) and in "Inbox": so it is
     in the main chunk, carries its own styles, and is the one component of the workflows that speaks with the service itself. An answer names its question by
     `since`; while it is on its way, and after it went, nothing here can be pressed until the question is another one. What the service refuses is said under the
     buttons until the next press. -->
<script lang="ts">
  import { flushSync, tick, type Snippet } from 'svelte';
  import { OfflineError } from './api';
  import { flowApi, insist, refusalWords, sendAnswer, unheard, usd, type Money, type Refused, type Rounds, type RunOpen } from './flowsLite';
  import { t, locale } from './i18n';
  import { toast } from './toast.svelte';
  /** Beyond the contract, all optional: `ws` — the workspace, for the words of a refusal; `going` — other steps of the run go on, so it is stopped and not closed; `lead` — a button that
   *  stands first in the row (the chat that asks for a permission); `onlate` — somebody else was first: whoever takes it says so, else a toast does. Both are told which step was answered:
   *  the owner may look at another one by then. */
  let { flow, run, step, can, since, money, rounds = null, whole = true, failed = false, onanswer, onopen, ws = '', going = false, lead, onlate }: {
    flow: string; run: number; step: string; can: string[]; since: number; money: Money | null; /** of a circle whose rounds are used up: how many more a press gives */ rounds?: Rounds | null; whole?: boolean; failed?: boolean; onanswer: (o: RunOpen, step: string) => void; onopen?: () => void;
    ws?: string; going?: boolean; lead?: Snippet; onlate?: (o: RunOpen, step: string) => void } = $props();
  const uid = $props.id();
  const ORDER = ['allow', 'again', 'yes', 'no', 'more', 'rounds', 'go', 'retry', 'take', 'return'];
  /** the answers to a text: they need the whole of it to be read */
  const READ = ['allow', 'yes', 'no'];
  const REMARK = 4000;

  const question = $derived(`${flow}|${run}|${step}|${since}`);
  let busy = $state(''), gone = $state(''), said = $state.raw<{ of: string; words: string } | null>(null);
  // svelte-ignore state_referenced_locally
  let back = $state<string | null>(unfolded === `${flow}|${run}|${step}|${since}` ? unfolded : null), remark = $state(remarks.get(unfolded) ?? ''), field = $state<HTMLTextAreaElement | null>(null), root = $state<HTMLElement | null>(null);
  /** "Send back…" is unfolded: for this question, not for the next one */
  const open = $derived(back === question);
  const off = $derived(busy !== '' || gone === question);
  const words = $derived(said?.of === question ? said.words : '');
  const list = $derived(ORDER.filter((w) => can.includes(w) && (whole || !onopen || !READ.includes(w)) && (w !== 'more' || !!money)));
  const main = $derived(open || lead || (!whole && onopen) || ['yes', 'no'].includes(list[0]) ? '' : list[0]);
  const ends = $derived(failed && !going), long = $derived([...remark].length > REMARK);
  const label = (w: string): string => (w === 'more' ? t('fl.a.more', { usd: usd(money!.add_usd) }) : w === 'rounds' ? t('fl.a.rounds', { n: rounds?.add || '' }).trim() : w === 'retry' ? t(failed ? 'fl.a.retry' : 'fl.a.now') : t(`fl.a.${w}`));

  const why = (e: unknown): string => {
    const own = e instanceof Error ? e.message : '';
    // (a step is not repeated before what was typed is saved: those words come with the refusal)
    if (unheard(e)) return e instanceof OfflineError && own !== t('api.offline') ? own : t('fl.a.offline');
    return !ws && /^workspace_/.test((e as Refused).why ?? '') ? own : refusalWords(e, ws);
  };
  /** One at a time: a second press finds `busy` before the page is drawn again. */
  async function go(what: string, ask: () => Promise<{ open: RunOpen; late: boolean }>) {
    if (busy || gone === question) return; const of = question, id = step; busy = what; said = null;
    try {
      const r = await ask(); keep(of, ''); if (unfolded === of) unfolded = '';
      if (r.late) { if (onlate) onlate(r.open, id); else { toast(t('fl.r.late'), 'info'); onanswer(r.open, id); } } else { gone = of; onanswer(r.open, id); }
    } catch (e) {
      said = { of, words: why(e) };
      // (a button that was switched off under the finger has let the focus go: the next press is the same one)
      void tick().then(() => { const at = document.activeElement; if (!at || at === document.body) root?.querySelector<HTMLElement>(`[data-answer="${what === 'return' ? 'give' : what}"]`)?.focus({ preventScroll: true }); });
    } finally { busy = ''; }
  }
  const send = (what: string, more: { text?: string; usd?: number } = {}) => { const [a, b, c, d] = [flow, run, step, since]; return go(what, () => sendAnswer(a, b, c, { do: what, since: d, ...more })); };
  function press(w: string) {
    if (w !== 'return') return void send(w, w === 'more' ? { usd: money!.add_usd } : {});
    if (open) { fold(); return; } said = null; remark = remarks.get(question) ?? ''; back = unfolded = question;
    // (at once, while the press lasts: a phone brings its keyboard up only then)
    flushSync(); field?.focus({ preventScroll: true });
  }
  function fold() { back = null; unfolded = ''; }
  /** the remark with its button is seen whole: when it unfolds, while it grows, and when the keyboard of the phone takes half of the screen */
  function inSight(node: HTMLElement) {
    const vv = window.visualViewport, look = () => { if (!node.contains(document.activeElement) && document.activeElement !== document.body) return; node.scrollIntoView({ block: 'nearest' }); };
    const ro = new ResizeObserver(look); ro.observe(node); vv?.addEventListener('resize', look); return { destroy: () => { ro.disconnect(); vv?.removeEventListener('resize', look); } };
  }
  function give() { const text = remark.trim(); if (text && !long) void send('return', { text }); }
  function end() {
    if (busy) return; const [a, b] = [flow, run]; if (!window.confirm(t(ends ? 'fl.a.endAsk' : 'fl.a.stopAsk', { n: b }))) return;
    void go('stop', async () => ({ open: await insist(() => flowApi.stop(a, b)), late: false }));
  }
</script>

<div class="fl-ans" bind:this={root} data-flow-answer aria-busy={busy ? 'true' : undefined}>
  <div class="fl-ans-row">
    {@render lead?.()}
    {#if !whole && onopen}<button class="primary" data-answer="whole" onclick={onopen}>{t('fl.a.whole')}</button>{/if}
    {#each list as w (w)}
      <button class:primary={w === main} data-answer={w} disabled={off || (!whole && READ.includes(w))} aria-expanded={w === 'return' ? open : undefined} onclick={() => press(w)}>{#if busy === w && !open}<i class="fl-ans-spin" aria-hidden="true"></i>{/if}{label(w)}</button>
    {/each}
    <button class="danger" data-answer="stop" disabled={off} onclick={end}>{#if busy === 'stop'}<i class="fl-ans-spin" aria-hidden="true"></i>{/if}{t(ends ? 'fl.a.end' : 'fl.a.stop')}</button>
  </div>
  {#if open}
    <div class="fl-ans-back" use:inSight>
      <label for={uid}>{t('fl.a.remark')}</label>
      <textarea bind:this={field} bind:value={remark} id={uid} rows="3" placeholder={t('fl.a.remarkPh')} data-answer-text aria-invalid={long ? 'true' : undefined} readonly={off}
        oninput={() => keep(question, remark)} onkeydown={(e) => { if (e.key === 'Enter' && (e.ctrlKey || e.metaKey) && !e.isComposing) { e.preventDefault(); give(); } else if (e.key === 'Escape') { e.preventDefault(); e.stopPropagation(); fold(); } }}></textarea>
      {#if long}<p class="fl-ans-no">{t('fl.r.too_long', { max: REMARK.toLocaleString(locale()) })}</p>{/if}
      <div class="fl-ans-row"><button class="primary" data-answer="give" disabled={off || long || !remark.trim()} onclick={give}>{#if busy === 'return'}<i class="fl-ans-spin" aria-hidden="true"></i>{/if}{t('fl.a.give')}</button></div>
    </div>
  {/if}
  {#if words}<p class="fl-ans-no" role="alert">{words}</p>{/if}
</div>

<style>
  /* (`holdPresses`: what comes to the place of an answered question takes no press for half a second; the three below set their own) */
  :global(:root[data-flow-still=""] .inbox), :global(:root[data-flow-still=""] .flows-main), :global(:root[data-flow-still=""] .fl-tool), :global(:root[data-flow-still=""] .fl-cross), :global(:root[data-flow-still=""] .fl-hit) { pointer-events: none !important; }
  /* (…and what has come by itself takes none for a little longer. What is pressed there alone: a swipe that begins on it scrolls the page) */
  :global(:root[data-flow-still="fresh"] .flows-main :is([data-flow-list], [data-step-run]) :is(button, summary, a, [role="button"])) { pointer-events: none !important; }
  .fl-ans { display: grid; grid-template-columns: minmax(0, 1fr); gap: 10px; min-width: 0; }
  .fl-ans-row { display: flex; flex-wrap: wrap; align-items: center; gap: 8px; min-width: 0; }
  /* (a long word of another language takes a second line, never the edge of the card) */
  .fl-ans-row > :global(button) { max-width: 100%; height: auto; min-height: 34px; padding-block: 5px; white-space: normal; overflow-wrap: anywhere; }
  .fl-ans-back { display: grid; grid-template-columns: minmax(0, 1fr); gap: 6px; scroll-margin: 12px; }
  .fl-ans-back label { font-size: 12.5px; color: var(--fg-3); }
  .fl-ans-back textarea { width: 100%; min-height: calc(3lh + 18px); max-height: calc(7lh + 18px); field-sizing: content; overflow-wrap: anywhere; }
  .fl-ans-back .fl-ans-row { margin-top: 2px; }
  .fl-ans-no { margin: 0; font-size: 12.5px; line-height: 1.45; color: var(--bad-text); overflow-wrap: anywhere; }
  .fl-ans-spin { flex: none; width: 12px; height: 12px; border-radius: 50%; border: 2px solid currentColor; border-right-color: transparent; animation: fla-turn .9s linear infinite; }
  @keyframes fla-turn { to { transform: rotate(360deg); } }
  @media (prefers-reduced-motion: reduce) { .fl-ans-spin { animation: none; } }
</style>
