<!-- The root of the page of workflows (a chunk of its own, flowsLite.ts `loadFlowPage`): it holds the workflow that is open, chooses the page for the width — the
     strip of a phone, the canvas from 600 px, either on an unfolded foldable, as the owner has chosen —, and mounts what stands over any of them: the chooser of a
     new step and the words for a screen reader. The place is `nav.at`, one for every width: a phone unfolded in the middle of an edit is at the same edit. -->
<script lang="ts">
  import './flow.css';
  import { onMount, tick, untrack, type Snippet } from 'svelte';
  import Icon from '../Icon.svelte';
  import { fold } from '../fold.svelte';
  import { t } from '../i18n';
  import { ui } from '../state.svelte';
  import { toast } from '../toast.svelte';
  import { viewport } from '../viewport.svelte';
  import { entryOf, stepName } from '../flowsLite';
  import { flows, type OpenFlow } from './open.svelte';
  import { nav, parentOf } from './nav.svelte';
  import { runWords } from './say';
  import FlowList from './FlowList.svelte';
  import FlowNew from './FlowNew.svelte';
  import FlowBoard from './FlowBoard.svelte';
  import FlowPhone from './FlowPhone.svelte';
  import FlowRunPage from './FlowRunPage.svelte';
  import { removeFlow } from './FlowWindows.svelte';
  import StepAdd from './StepAdd.svelte';
  let { head }: { head: Snippet } = $props();
  onMount(() => nav.mount());
  let width = $state(typeof innerWidth === 'number' ? innerWidth : 1440);
  const at = $derived(nav.at);
  const f = $derived(at.flow ? flows.open(at.flow) : null);
  $effect(() => f?.watch());
  // an address asks for a place — a push, a card of "Inbox", the head of a step's chat —: it is taken once this page is there, the pages before it get entries too
  $effect(() => { const want = ui.flowWant; if (want) untrack(() => { ui.flowWant = null; nav.jump(want); }); });

  // Deleted: every page of the workflow is left at once, back to the list. Here the one who did it has said so, on another device this page does.
  let told: OpenFlow | null = null;
  $effect(() => { const x = f, p = nav.at; if (x?.gone && p.flow) untrack(() => {
    if (told !== x && !x.erasedHere) toast(x.row ? t('fl.sv.gone', { name: x.row.name }) : t('fl.r.gone'), 'info'); told = x;
    const deep = entryOf(history.state)?.deep ?? 0; if (deep > 0) history.go(-deep); else nav.to({ flow: null }, 'swap');
  }); });
  // an edit has taken the run off the cards: its place goes with it (not from under the settings of a step that are open: the next Back leads to what is there then)
  $effect(() => { const off = !!at.run && !at.form && !!f && f.picked === null; if (off) untrack(() => nav.up()); });
  // the chooser without what it was opened for (a reload, the browser's "forward"): the arrows of that moment are not known any
  // more
  $effect(() => { const lost = !!at.add && !nav.addAt; if (lost) untrack(() => nav.to(parentOf(nav.at), 'swap')); });

  /** the strip, or the canvas; what is open stands in the panel, under or beside it */
  const split = $derived<'' | 'panel' | 'below' | 'beside'>(fold.span || width < 600 ? '' : width >= 860 ? 'panel' : viewport.short ? 'beside' : 'below');
  const strip = $derived(split === '' || (split !== 'panel' && flows.choice === 'strip'));

  // The keyboard goes with the page: where its place went away with the page before — to the row it was opened from, back on the list or on the workflow, else to the way back of the new one
  const sheet = $derived(!at.flow ? (at.fresh ? 'new' : 'list') : `${at.flow}|${split === '' && (at.run || at.runs) ? 'run' : ''}`);
  let was = { sheet: '', flow: '' };
  $effect(() => { const s = sheet, flow = at.flow ?? ''; untrack(() => {
    const before = was; was = { sheet: s, flow }; if (!before.sheet || before.sheet === s) return;
    void tick().then(() => { if (document.activeElement && document.activeElement !== document.body) return; const from = !flow && before.flow ? `[data-flow="${CSS.escape(before.flow)}"]` : flow === before.flow ? '[data-flow-run]' : ''; ((from && document.querySelector<HTMLElement>(`.flows-main ${from}`)) || document.querySelector<HTMLElement>('.flows-main [data-flow-back]'))?.focus({ preventScroll: true }); });
  }); });

  // ---- for a screen reader: every change of the state of the run that is shown (what was connected and deleted is said by the page it was done on)
  let live = $state('');
  let run = ''; $effect(() => { const x = f, r = x?.run, on = !!r?.open, words = r ? `${t('fl.run', { n: r.n })}: ${runWords(r, x!.ws).word}${r.step ? ` · ${stepName(r.step)}` : ''}` : ''; untrack(() => { if (words && run && words !== run && (on || run.startsWith(`${t('fl.run', { n: r!.n })}:`))) live = words; run = words; }); });
</script>

<svelte:window bind:innerWidth={width} />

{#snippet bare(name: string, inside: Snippet)}
  <main class="main flows-main" data-flow-page="plain"><div class="top fl-top"><button class="icon ghost" aria-label={t('fl.back')} title={t('fl.back')} data-flow-back onclick={nav.up}><Icon name="chevronLeft" /></button><h1 class="ell">{name}</h1></div>
    <div class="content page">{@render inside()}</div></main>
{/snippet}

{#if !f}{#if at.fresh}<FlowNew />{:else}<FlowList {head} />{/if}
{:else if f.gone}{@render bare('', nothing)}{#snippet nothing()}{/snippet}
{:else if !f.ready}
  {@render bare('', reading)}
  {#snippet reading()}{#if f.err}<div class="load-warning" role="alert"><span>{f.err}</span><button class="sm" onclick={() => f.again()}>{t('common.retry')}</button></div>{:else}<p class="muted sm" role="status">{t('common.loading')}</p>{/if}{/snippet}
{:else if f.locked === 'unreadable'}
  {@render bare(f.row?.name ?? '', unread)}
  {#snippet unread()}<div class="empty"><span class="ic"><Icon name="alert" size="l" /></span><span>{t('fl.p.unreadable')}</span><button class="danger" data-flow-remove onclick={() => void removeFlow(f)}><Icon name="trash" size="s" />{t('fl.del.item')}</button></div>{/snippet}
{:else}
  {#key f}
    {#if split === '' && (at.run || at.runs)}<FlowRunPage {f} />
    {:else if strip}<FlowPhone {f} split={split === 'panel' ? '' : split} />
    {:else}<FlowBoard {f} split={split === '' ? 'below' : split} />{/if}
  {/key}
  {#if at.add && nav.addAt}<StepAdd {f} at={nav.addAt} ways={strip && flows.laid === 'list'} onpick={(id) => nav.to({ flow: f.id, step: id, form: true }, 'swap')} onclose={nav.up} />{/if}
{/if}
<div class="fl-live" role="status" aria-live="polite">{live}</div>

<style>
  .fl-live { position: absolute; width: 1px; height: 1px; overflow: hidden; clip-path: inset(50%); white-space: nowrap; }
  /* what the pages of the strip and the plain ones share: a bar as low as a phone's, the box that scrolls under it, a refusal, a grey line */
  @media (max-width: 599px) { :global(.fl-top) { gap: 6px; } } :global(:root[data-span="book"] .fl-top) { gap: 6px; padding: 0 8px; } :global(.fl-top > *) { flex: none; } :global(.fl-top > .sp) { flex: 1 1 0; } :global(.fl-top > h1) { flex: 0 1 auto; min-width: 0; font-size: 15px; font-weight: 600; }
  :global(.fl-body) { flex: 1; min-height: 0; overflow: hidden auto; overscroll-behavior: contain; display: flex; flex-direction: column; padding-bottom: 20px; } :global(.fl-body > *) { flex: none; }
  :global(.fl-note) { margin: 0; padding: 4px 16px; font-size: 12px; line-height: 16px; color: var(--fg-3); overflow-wrap: anywhere; } :global(.fl-note.warn) { color: var(--warn-text); } :global(.fl-note::first-letter) { text-transform: uppercase; }
  :global(.fl-no) { display: flex; align-items: center; gap: 8px; margin: 8px 12px 0; padding: 2px 2px 2px 12px; border: 1px solid var(--bad); border-radius: var(--r-2); background: var(--bad-soft); color: var(--bad-text); font-size: 13px; line-height: 18px; }
  :global(.fl-no > span) { flex: 1; min-width: 0; padding: 7px 0; overflow-wrap: anywhere; } :global(.fl-no > button) { flex: none; }
</style>
