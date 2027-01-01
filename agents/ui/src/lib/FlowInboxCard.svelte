<!-- A card of the group `flows` of "Inbox": a step of a run that waits for the owner, or fell — whose it is, what it asks, the text it asks about, and the buttons
     that answer it. What was not read to its end is not allowed from here: the text is cut to 600 characters, and "Read it whole" leads to the whole of it. An
     answer takes the card away at once. -->
<script lang="ts">
  import { tick } from 'svelte';
  import Icon from './Icon.svelte';
  import PlanText from './PlanText.svelte';
  import FlowAnswer from './FlowAnswer.svelte';
  import { t } from './i18n';
  import { data, ui } from './state.svelte';
  import { holdPresses, needWords, stepName, undecided, type FlowCard } from './flowsLite';
  let { c }: { c: FlowCard } = $props();
  let card = $state<HTMLElement | null>(null);
  const failed = $derived(c.state === 'failed'), words = $derived(needWords(c));
  /** of a condition the agent gave no clear answer to, or none: its question first, then what is wrong */
  const asked = $derived(undecided(c, c.step.kind) ? c.question.trim() : '');
  /** "Allow", "Yes" and "No" only where the whole text is seen */
  const can = $derived(c.whole || c.why === 'money' || failed ? c.can : c.can.filter((x) => !['allow', 'yes', 'no'].includes(x)));
  const open = () => ui.openFlow({ flow: c.flow, run: c.run, step: c.step.id });
  /** another step of the same run waits: it is stopped, not closed (of one that only works the card does not know: the question before the end says it) */
  const going = $derived(data.flowsOpen.some((x) => x.key !== c.key && x.flow === c.flow && x.run === c.run && x.state === 'waiting'));
  /** a card that goes — answered here or elsewhere, a bot's question above — takes this one up, under the finger that was at it */
  let many = 0; $effect(() => { const n = data.asksOpen.length + data.flowsOpen.length; if (n < many) holdPresses(); many = n; });
  /** the card goes with the buttons the owner was at: he is at the next one then, or at the head of the column */
  async function answered() {
    const all = [...document.querySelectorAll<HTMLElement>('[data-flow-card]')], i = card ? all.indexOf(card) : -1, next = all[i + 1] ?? all[i - 1] ?? document.querySelector<HTMLElement>('[data-inbox-wait-head]');
    data.flowAnswered(c.key); await tick(); if (!document.activeElement || document.activeElement === document.body) next?.focus();
  }
</script>

<div class="item card-s fl-card" class:failed tabindex="-1" bind:this={card} data-flow-card={c.key} data-flow-why={c.why || undefined}>
  <div class="who"><Icon name="fork" size="s" /><span class="ask-task fl-whose"><b>{c.name}</b>{' · '}{t('fl.run', { n: c.run })}{' · '}{t('fl.inStep', { step: stepName(c.step) })}</span><span class="fl-at">{c.project}</span><span class="sp"></span><button class="xs ghost" data-flow-open aria-label="{t('inbox.open')}: {c.name}" onclick={open}>{t('inbox.open')} <Icon name="arrowUR" size="s" /></button></div>
  {#if asked}<p class="fl-need">{asked}</p>{/if}
  <p class="fl-need" class:more={!!asked} class:bad={failed}>{words}</p>
  {#if c.preview}{#if c.whole}<PlanText text={c.preview} />{:else}<div class="fl-part"><p>{c.preview}…</p></div>{/if}{/if}
  <FlowAnswer flow={c.flow} run={c.run} step={c.step.id} {can} since={c.since} money={c.money} rounds={c.rounds} whole={c.whole} {failed} {going} ws={c.project} onanswer={() => void answered()} onopen={c.preview && !c.whole ? open : undefined} />
</div>

<style>
  .fl-card > :global(:last-child) { margin-top: 4px; } .fl-card:focus { outline: none; } .fl-card:focus-visible { box-shadow: 0 0 0 2px rgb(var(--accent-rgb) / .6); }
  .fl-whose { min-width: 0; overflow-wrap: anywhere; }
  .fl-at { flex: none; padding: 0 7px; border-radius: 999px; border: 1px solid var(--line-2); font-size: 11.5px; line-height: 18px; color: var(--fg-2); }
  .fl-need { margin: 0; font-size: 13.5px; font-weight: 600; line-height: 19px; overflow-wrap: anywhere; } .fl-need.more { font-size: 13px; font-weight: 400; color: var(--fg-2); } .fl-need.bad { font-weight: 400; color: var(--bad-text); }
  .fl-part { max-height: 180px; overflow: hidden auto; padding: 8px 10px; background: var(--bg-4); border: 1px solid var(--line-1); border-radius: var(--r-1); font-size: 13px; line-height: 1.5; white-space: pre-wrap; overflow-wrap: anywhere; } .fl-part p { margin: 0; }
</style>
