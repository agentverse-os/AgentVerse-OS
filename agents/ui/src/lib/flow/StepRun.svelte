<!-- What a step did in the run that is shown: its state with the try, the time and the money; what it asks, or why it fell; the whole text the owner decides on,
     with the answers under it; what came in; its own answer; the ways to its chat and its settings. It draws no frame and no name of the step: the panel has them in
     its head, the page of the phone in its card. The long texts are read while it is here. Beside a question only the text of that very question is shown: until it
     is read, "Allow" cannot be pressed. -->
<script lang="ts">
  import { onDestroy, tick, untrack } from 'svelte';
  import Icon from '../Icon.svelte';
  import Md from '../Md.svelte';
  import PlanText from '../PlanText.svelte';
  import FlowAnswer from '../FlowAnswer.svelte';
  import { holdPresses, needWords, stepName, undecided, type RunOpen, type RunStep, type StepOpen, type StepRef } from '../flowsLite';
  import { t, tn, locale } from '../i18n';
  import { actions, data } from '../state.svelte';
  import { toast } from '../toast.svelte';
  import { stepOf } from './graph';
  import { watchDoing } from './doing';
  import { nav } from './nav.svelte';
  import type { OpenFlow } from './open.svelte';
  import { answerLine, byWords, cost, dotOf, gistOf, isQuiet, laterWords, needOfRound, roundOf, span, speaks, startCame, tellWords, wsDown } from './say';
  import { wordsOf } from './parts.svelte';
  /** `bare` — its clock is in sight already: over the card and in the bar of a phone; `headless` — it stands under its row of the list, which has its name and the whole of its state; what the step was told to do is
   *  read here then. `onanswer` — with the step that was answered: another one may be told of by then; `onread` — the owner has unfolded a text here, and reads it */
  let { f, id, bare = false, headless = false, onform, onanswer, onread }: { f: OpenFlow; id: string; bare?: boolean; headless?: boolean; onform?: () => void; onanswer?: (step: string) => void; onread?: () => void } = $props();
  const key = $derived(id);
  $effect(() => f.watchStep(key));

  const run = $derived(f.run), rs = $derived(f.stepRun(key)), look = $derived(f.look(key));
  /** the step as this run has it; one that was deleted since is still in the run's own scheme */
  const own = $derived((f.runGraph && stepOf(f.runGraph, key)) || (f.drawn && stepOf(f.drawn, key)) || null);
  const kind = $derived(own?.kind ?? ''), st = $derived(rs?.state ?? '');
  /** the long texts of this very state: an older read says nothing of a newer question */
  const got = $derived.by(() => { const v = f.opened.value, r = rs, k = key; return v && r && v.step.id === k && v.step.since === r.since ? v : null; });
  const failed = $derived(st === 'failed' || st === 'stopped'), waits = $derived(st === 'waiting');
  /** the owner decides on what came in: it is shown whole, over the buttons */
  const decides = $derived(!!rs && (waits && rs.why === 'ask' || undecided(rs, kind)));
  // What can be answered has changed while the owner looks at it — the step fell, or asks; the text of the question is there and "Allow" can be pressed —: it stands
  // where his finger was going, to "Open the chat" as like as not, and for a moment takes no press (flowsLite.ts). What has opened by itself is held by the page
  // that opened it: it knows who did
  let before: string | null = null;
  $effect(() => { const r = rs, as = r?.can.length ? `${r.state}|${r.since}|${!decides || !!got}` : ''; untrack(() => { if (before !== null && as && as !== before) holdPresses(true); before = as; }); });
  /** …and where nothing is decided, the last read of the same try stands while the new one is on its way: the page does not fold and unfold at every step of the run */
  const has = $derived.by(() => { const v = f.opened.value, r = rs, k = key, g = got, strict = decides; return g ?? (!strict && v && r && v.step.id === k && v.step.attempt === r.attempt ? v : null); });
  /** (a read is mostly quicker than the eye: the word for it comes when it is not) */
  let slow = $state(false);
  $effect(() => { const on = !!rs && !has; if (!on) { slow = false; return; } const c = setTimeout(() => { slow = true; }, 400); return () => clearTimeout(c); });
  const question = $derived(typeof own?.question === 'string' ? own.question.trim() : '');
  const asked = $derived(kind === 'ask' ? question || t('fl.w.ask') : kind === 'condition' && own?.by !== 'words' ? question : '');

  /** an exact check has no question: what it looks for stands in its place */
  const check = $derived(kind === 'condition' && own?.by === 'words' ? `${byWords(own)}: ${wordsOf(own.words).map((w) => `«${w}»`).join(', ')}` : '');

  /** a step whose turn has not come: what it will do, whole */
  const plan = $derived(own && (!rs || st === 'queued') ? gistOf(own, f.ws) : null);
  /** …and in the list what it was told to do, whatever has come of it. (A question and what a condition asks are said above, a message that went is read as it went) */
  const task = $derived(headless && own && rs && st !== 'queued' && (speaks(kind) || (kind === 'send' && st !== 'done')) ? gistOf(own, f.ws) : null);
  /** ten lines of it stand there, the rest is asked for: `long` — there is a rest */
  let long = $state(false), unfolded = $state(false);
  function ten(node: HTMLElement) { const look = () => { if (!unfolded) long = node.scrollHeight - node.clientHeight > 2; }, ro = new ResizeObserver(look); ro.observe(node); look(); return { destroy: () => ro.disconnect() }; }
  /** "waits for you since 03:24 · try 2 · 10 min · ≈ $0,12" */
  const line = $derived(headless ? '' : tellWords(f, key, bare));
  /** what is said beside the question: the cause of an unclear answer, the sum, why it fell, when it goes on */
  const more = $derived.by((): string => { const r = rs; if (!r) return ''; if (r.state === 'paused') return laterWords(r, f.ws); return r.state === 'waiting' && r.why === 'ask' ? '' : needWords({ ...r, question, step: own, project: f.ws }); });
  const ended = $derived(!!run && !run.open);
  /** other steps of this run go on or wait: it is stopped, not closed */
  const going = $derived(run?.state !== 'failed');
  const chat = $derived(f.chat(key));
  /** Why there is no chat to open: its workspace does not run or does not answer (`down`), or it was cleaned up or deleted (`gone`). (One that was never made, or is
   * gone with the words of the fault, is not "cleaned up") */
  const chatless = $derived.by((): '' | 'down' | 'gone' => {
    const r = rs, none = !chat && speaks(kind), over = ['done', 'failed', 'stopped'].includes(st), down = wsDown(f.ws) || data.project(f.ws)?.reachable === false; if (!r || !none || ['not_started', 'lost', 'workspace_gone'].includes(r.why)) return '';
    return r.chat && down ? 'down' : over ? 'gone' : '';
  });
  const starting = $derived(!!data.startingOf(f.ws));
  /** what the agent does now, while it works */
  let doing = $state('');
  const works = $derived(st === 'working' && kind === 'agent' ? chat : ''), engine = $derived(typeof own?.engine === 'string' ? own.engine : '');
  $effect(() => { const c = works, ws = f.ws, e = engine; doing = ''; if (c && ws) return watchDoing(ws, c, e, (line) => { doing = line; }); });

  /** somebody else was first: said here, where the buttons were, until the step goes on */
  let late = $state.raw<{ step: string; since: number | undefined } | null>(null), alive = true;
  onDestroy(() => { alive = false; });
  const beaten = $derived(!!late && late.step === key && late.since === rs?.since);
  /** (an answer turns the view to the run; one that came too late leaves it where the owner looks. On a phone the page goes on with the run by itself: the question
   *  is gone with the words under it, and a press on "Allow" that has allowed nothing would look like one that did — there a message says it) */
  function lost(o: RunOpen, step: string) { f.late(o); late = { step, since: o.steps.find((s) => s.id === step)?.since }; void tick().then(() => { if (!alive || step !== key) toast(t('fl.r.late'), 'info'); }); }
  /** (the owner may have gone to another step while it was on its way: what he looks at now stays) */
  function went(o: RunOpen, step: string) { const here = alive && step === key; late = null; f.took(o); if (here) onanswer?.(step); }

  // ---- the rounds before: each with its time, its money and its answer, the newest first; the whole of an answer is read when it is unfolded
  const earlier = $derived(has?.before ?? []);
  let old = $state.raw<Record<string, StepOpen | string>>({});
  $effect(() => { void key; void run?.n; untrack(() => { old = {}; }); });
  async function unfoldRound(b: RunStep) { onread?.(); const lap = b.lap ?? '', of = key; if (!lap || typeof old[lap] === 'object') return; try { const o = await f.round(of, lap); if (alive && of === key) old = { ...old, [lap]: o }; } catch (e) { if (alive && of === key) old = { ...old, [lap]: f.words(e) }; } }
  const roundLine = (b: RunStep): string => [b.worked_s >= 1 ? span(b.worked_s) : '', cost(b), b.state === 'done' ? '' : needOfRound(b)].filter(Boolean).join(' · ');
  let copied = $state(false), copyT: ReturnType<typeof setTimeout> | undefined;
  async function copy() {
    const text = has?.answer.text ?? '';
    try { await navigator.clipboard.writeText(text); } catch { const e = document.createElement('textarea'); e.value = text; e.style.cssText = 'position: fixed; opacity: 0'; document.body.appendChild(e); e.select(); try { document.execCommand('copy'); } finally { e.remove(); } }
    copied = true; clearTimeout(copyT); copyT = setTimeout(() => { copied = false; }, 2000);
  }
  const cutWords = (n: number) => (n > 0 ? tn('fl.o.cut', n, { n: n.toLocaleString(locale()) }) : '');
  /** The answers stay in sight while the text they answer is read: at the lower edge of whatever box scrolls here, its padding too (a browser keeps that free of what sticks). `data-over` —
   *  they lie over what stands before them now. */
  function dock(node: HTMLElement) {
    let box = node.parentElement; while (box && !/auto|scroll/.test(getComputedStyle(box).overflowY)) box = box.parentElement; node.style.setProperty('--end', box ? `-${getComputedStyle(box).paddingBottom}` : '0px');
    const look = () => { const p = node.previousElementSibling; node.toggleAttribute('data-over', !!p && node.getBoundingClientRect().top < p.getBoundingClientRect().bottom - 1); };
    const ro = new ResizeObserver(look); for (const e of [box, node.parentElement]) if (e) ro.observe(e); box?.addEventListener('scroll', look, { passive: true }); look(); return { destroy: () => { ro.disconnect(); box?.removeEventListener('scroll', look); } };
  }
  /** a text that goes on under its lower edge says so with a shade there: a box that scrolls looks like one that ends */
  function edge(node: HTMLElement) {
    const box = () => node.querySelector<HTMLElement>('.plan-text'), look = () => { const b = box(); node.toggleAttribute('data-more', !!b && b.scrollHeight - b.clientHeight - b.scrollTop > 2); };
    const ro = new ResizeObserver(look), b = box(); if (b) { ro.observe(b); for (const c of b.children) ro.observe(c); } node.addEventListener('scroll', look, true); look();
    return { destroy: () => { ro.disconnect(); node.removeEventListener('scroll', look, true); } };
  }
</script>

{#snippet texts(l: { from: StepRef; text: string; cut: number }[], whole = false)}
  {#each l as r, i (i)}
    <div class="fl-came" class:fl-whole={whole} data-came={r.from.id}>
      <span class="fl-from">{r.from.kind === 'start' ? t('fl.o.fromStart') : t('fl.o.from', { step: stepName(r.from) })}</span>
      {#if !r.text}<p class="fl-quiet">{t('fl.l.quiet')}</p>{:else}{@const text = r.from.kind === 'start' ? startCame(run?.what, r.text) : r.text}{#key text}<div class="fl-edge" use:edge><PlanText {text} /></div>{/key}{/if}
      {#if r.cut}<span class="fl-cut">{cutWords(r.cut)}</span>{/if}
    </div>
  {/each}
{/snippet}
{#snippet does(g: { text: string; line: string }, head = '')}
  <div class="fl-part" data-plan data-task={head ? '' : undefined}>
    {#if head}<span class="fl-h">{head}</span>{/if}
    {#if g.text}{#if headless}<p class="fl-said fl-remark"><span class:fl-ten={!unfolded} use:ten>{g.text}</span></p>{#if long && !unfolded}<button class="ghost sm fl-rest" data-whole onclick={() => { unfolded = true; onread?.(); }}>{t('fl.c.whole')}<Icon name="chevD" size="s" /></button>{/if}{:else}<p class="fl-said fl-remark">{g.text}</p>{/if}{/if}
    {#if g.line}<p class="fl-quiet">{g.line}</p>{/if}
  </div>
{/snippet}
<!-- what came in, folded; the owner's remark; its own answer -->
{#snippet came()}{#if has && !decides && has.received.length}{#key key}<details class="fl-in" ontoggle={(e) => { if (e.currentTarget.open) onread?.(); }}><summary>{t('fl.o.came')} ({has.received.length})</summary><div class="fl-ins">{@render texts(has.received)}</div></details>{/key}{/if}{/snippet}
{#snippet remark()}{#if has?.remark}<div class="fl-part"><span class="fl-h">{t('fl.o.remark')}</span><p class="fl-said fl-remark">{has.remark}</p></div>{/if}{/snippet}
{#snippet said()}
  {#if has && (speaks(kind) || kind === 'send') && (has.answer.text || (st === 'done' && got) || isQuiet(kind, rs))}
    <div class="fl-part" data-answer-of={key}>
      <div class="fl-head"><span class="fl-h">{t(kind === 'send' ? 'fl.o.sent' : 'fl.o.answer')}</span>{#if has.answer.text}<button class="sm ghost" data-copy onclick={copy}><Icon name={copied ? 'check' : 'copy'} size="s" />{t(copied ? 'md.copied' : 'md.copy')}</button>{/if}</div>
      {#if !has.answer.text}<p class="fl-quiet">{t(isQuiet(kind, rs) ? 'fl.l.quiet' : 'fl.o.none')}</p>
      {:else}<div class="fl-said">{#if kind === 'send'}<p class="fl-plain">{has.answer.text}</p>{:else}<Md text={has.answer.text} rich={false} names={null} />{/if}</div>{/if}
      {#if has.answer.cut}<span class="fl-cut">{cutWords(has.answer.cut)}</span>{/if}
    </div>
  {/if}
{/snippet}
<!-- the rounds before, one below the other -->
{#snippet rounds()}
  {#if earlier.length}
    <div class="fl-part" data-rounds><span class="fl-h">{t('fl.o.rounds')}</span>
      {#each earlier as b (b.lap)}{@const o = old[b.lap ?? '']}
        <details class="fl-in fl-round" data-round={b.lap} ontoggle={(e) => { if (e.currentTarget.open) void unfoldRound(b); }}><summary><span><b>{t('fl.o.round', { n: roundOf(b) })}</b>{#if roundLine(b)}{' · '}{roundLine(b)}{/if}{#if b.exit}{' · '}{t(`fl.sp.${b.exit}`)}{/if}</span>{#if b.preview}<span class="fl-round-a">{answerLine(b.preview)}</span>{/if}</summary>
          {#if typeof o === 'string'}<p class="fl-quiet">{o}</p>{:else if !o}<p class="fl-quiet" role="status">{t('common.loading')}</p>
          {:else}{#if o.answer.text}<div class="fl-said">{#if kind === 'send'}<p class="fl-plain">{o.answer.text}</p>{:else}<Md text={o.answer.text} rich={false} names={null} />{/if}</div>{:else}<p class="fl-quiet">{t(isQuiet(kind, b) ? 'fl.l.quiet' : 'fl.o.none')}</p>{/if}{#if o.answer.cut}<span class="fl-cut">{cutWords(o.answer.cut)}</span>{/if}
            {#if o.received.length}<div class="fl-ins">{@render texts(o.received)}</div>{/if}{/if}
        </details>{/each}
    </div>
  {/if}
{/snippet}
{#snippet toChat()}<button class="primary" data-answer="chat" onclick={() => nav.chat(f.ws, chat)}><Icon name="chat" size="s" />{t('item.openConv')}</button>{/snippet}
<!-- (in a row of the list the ways out of here stand side by side: on the narrowest phone in a word each) -->
{#snippet word(whole: string, brief: string)}{#if headless}<span class="fl-long">{whole}</span><span class="fl-brief">{brief}</span>{:else}{whole}{/if}{/snippet}
{#snippet toStart()}<button class="primary" data-answer="ws" disabled={starting} onclick={() => void actions.startWorkspace(f.ws)}>{t(starting ? 'ask.starting' : 'ask.start')}</button>{/snippet}

<div class="fl-sr" data-step-run={key} data-state={st || 'none'}>
  {#if !run}<p class="fl-quiet">{t('fl.o.pick')}</p>
  {:else}
    {#if line}<div class="fl-state" data-tone={look.tone}><span class="fl-mark" aria-hidden="true">{#if st === 'working'}<i class="fl-spin"></i>{:else if look.tone === 'pause'}<Icon name="pause" size="s" />{:else}<i class="dot {dotOf(look.tone)}"></i>{/if}</span><span class="fl-w">{line}</span></div>{/if}
    {#if asked && rs}<p class="fl-ask">{asked}</p>{:else if check && rs}<p class="fl-more">{check}</p>{/if}
    {#if more}<p class="fl-more" class:bad={failed} data-step-why={rs?.why}>{more}</p>{/if}
    {#if doing}<p class="fl-more ell" data-now title={doing}>{t('fl.o.now', { what: doing })}</p>{/if}
    {#if plan && (plan.text || plan.line)}{@render does(plan)}{/if}

    {#if decides && got}{@render texts(got.received, true)}{/if}
    {#if rs && f.opened.err && !has}<div class="load-warning" role="alert"><span>{t('fl.o.failed', { why: f.opened.err })}</span><button class="sm" onclick={() => f.again()}>{t('common.retry')}</button></div>
    {:else if slow}<p class="fl-quiet" role="status">{t('common.loading')}</p>{/if}

    {#if beaten}<p class="fl-late" role="alert">{t('fl.r.late')}</p>{/if}
    {#if rs && !ended && (waits || failed || st === 'paused')}
      <div class="fl-dock" use:dock><FlowAnswer flow={f.id} run={run.n} step={key} can={rs.can} since={rs.since} money={rs.money} rounds={rs.rounds} whole={!decides || !!got} {failed} {going} ws={f.ws} onanswer={went} onlate={lost}
        lead={waits && (rs.why === 'permission' || rs.why === 'question') && chat ? toChat : st === 'paused' && rs.why === 'workspace_stopped' ? toStart : undefined} /></div>
    {/if}

    <!-- (under a row of the list the answer stands where the row began to tell it, and what the step was told and given after it: they are known) -->
    {#if headless}{@render said()}{#if task && (task.text || task.line)}{@render does(task, t(kind === 'send' ? 'fl.f.with' : 'fl.f.task'))}{/if}{@render remark()}{@render came()}{@render rounds()}
    {:else}{@render came()}{@render remark()}{@render said()}{@render rounds()}{/if}

    {#if (chat && !['permission', 'question'].includes(rs?.why ?? '')) || onform || chatless}
      <div class="fl-foot" class:fl-row-foot={headless}>
        {#if chatless}<p class="fl-quiet" data-chatless={chatless}>{t(chatless === 'down' ? 'fl.o.chatDown' : 'fl.o.chatGone', { workspace: f.ws })}</p>{/if}
        {#if (chat && !['permission', 'question'].includes(rs?.why ?? '')) || onform}<div class="fl-acts">
          {#if chat && !['permission', 'question'].includes(rs?.why ?? '')}<button data-chat title={headless ? t('item.openConv') : undefined} onclick={() => nav.chat(f.ws, chat)}><Icon name="chat" size="s" />{@render word(t('item.openConv'), t('fl.o.chatBrief'))}</button>{/if}
          {#if onform}<button data-to-form title={headless ? t('fl.o.settings') : undefined} onclick={onform}><Icon name="settings" size="s" />{@render word(t('fl.o.settings'), t('fl.o.setBrief'))}</button>{/if}
        </div>{/if}
      </div>
    {/if}
  {/if}
</div>

<style>
  .fl-sr { display: grid; grid-template-columns: minmax(0, 1fr); gap: 12px; align-content: start; min-width: 0; }
  .fl-sr p { margin: 0; }
  .fl-state { flex-wrap: nowrap; align-items: flex-start; }
  .fl-state > .fl-mark { display: grid; place-items: center; flex: none; width: 14px; height: 16px; }
  .fl-state > .fl-w { min-width: 0; }
  .fl-ask { font-size: 15px; font-weight: 600; line-height: 1.4; white-space: pre-wrap; overflow-wrap: anywhere; }
  .fl-more { font-size: 13px; line-height: 1.5; color: var(--fg-2); white-space: pre-wrap; overflow-wrap: anywhere; } .fl-more.ell { white-space: nowrap; }
  .fl-more.bad { color: var(--bad-text); }
  .fl-late { font-size: 12.5px; line-height: 1.45; color: var(--warn-text); }
  .fl-quiet, .fl-cut { font-size: 12.5px; line-height: 1.45; color: var(--fg-3); overflow-wrap: anywhere; }
  .fl-came, .fl-part, .fl-ins, .fl-foot { display: grid; grid-template-columns: minmax(0, 1fr); gap: 6px; min-width: 0; }
  .fl-ins { gap: 12px; padding-top: 8px; }
  /* (the ways out of here stand apart from the answers) */
  .fl-foot { gap: 10px; } .fl-sr > .fl-foot:not(:nth-child(-n + 2)) { padding-top: 12px; border-top: 1px solid var(--line-1); }
  .fl-foot.fl-row-foot { container-type: inline-size; } .fl-brief { display: none; } @container (max-width: 299.9px) { .fl-long { display: none; } .fl-brief { display: inline; } }
  /* (a task of many lines: its first ten, and "whole" under them) */
  .fl-ten { display: -webkit-box; -webkit-box-orient: vertical; -webkit-line-clamp: 10; line-clamp: 10; overflow: hidden; } .fl-rest { justify-self: start; margin-left: -10px; gap: 3px; color: var(--accent-text); }
  .fl-from, .fl-h { min-width: 0; font-size: 12.5px; font-weight: 600; color: var(--fg-3); overflow-wrap: anywhere; }
  .fl-cut { color: var(--warn-text); }
  .fl-edge { position: relative; min-width: 0; }
  /* The text that is decided on has no scrolling of its own: it is read with the page, and the answers stand at the lower edge over it (`--fl-ground` — what they stand on). With the remark
     unfolded they go with the page: the field needs the room. */
  .fl-whole :global(.plan-text) { max-height: none; }
  .fl-dock { position: sticky; bottom: var(--end, 0px); z-index: 2; margin-block: -10px; padding-block: 10px; background: var(--fl-ground, var(--bg-1)); } .fl-dock:has(:global([data-answer-text])) { position: static; }
  .fl-dock:global([data-over]):not(:has(:global([data-answer-text])))::before { content: ''; position: absolute; inset: auto 0 100%; height: 18px; background: linear-gradient(to top, var(--fl-ground, var(--bg-1)), transparent); pointer-events: none; }
  .fl-edge::after { content: ''; position: absolute; left: 1px; right: 1px; bottom: 1px; height: 44px; border-radius: 0 0 var(--r-1) var(--r-1); background: linear-gradient(to bottom, transparent, var(--bg-4) 88%); opacity: 0; pointer-events: none; transition: opacity var(--dur); }
  .fl-edge:global([data-more])::after { opacity: 1; }
  .fl-head { display: flex; align-items: center; gap: 8px; min-height: 28px; }
  .fl-head > .fl-h { flex: 1 1 auto; }
  /* (an answer that begins with a heading: the room over it is the box's) */
  .fl-said :global(.md > :first-child), .fl-edge :global(.md > :first-child) { margin-top: 0; }
  /* (the cells of a table wrap, as in the text that is decided on: a column out of sight says nothing) */
  .fl-said :global(:is(th, td)) { white-space: normal; overflow-wrap: break-word; }
  .fl-plain, .fl-remark { white-space: pre-wrap; overflow-wrap: anywhere; }
  .fl-round > summary { width: auto !important; display: grid !important; grid-template-columns: 18px minmax(0, 1fr); align-items: baseline !important; align-content: center; gap: 1px 0; list-style: none; } .fl-round > summary::-webkit-details-marker { display: none; } .fl-round > summary::before { content: '▸'; } .fl-round[open] > summary::before { content: '▾'; }
  .fl-round > summary > span { grid-column: 2; min-width: 0; overflow-wrap: anywhere; } .fl-round-a { color: var(--fg-3); overflow: hidden; display: -webkit-box !important; -webkit-box-orient: vertical; -webkit-line-clamp: 2; line-clamp: 2; } .fl-round[open] .fl-round-a { display: none !important; } .fl-round > :not(summary) { margin-top: 8px; } .fl-round + .fl-round { border-top: 1px solid var(--line-1); padding-top: 6px; }
  .fl-in > summary { width: fit-content; max-width: 100%; font-size: 12.5px; color: var(--fg-2); cursor: pointer; user-select: none; }
  /* (44 px to the finger, and no hole to the eye) */
  @media (pointer: coarse) { .fl-in, .fl-head { margin-block: -8px; } .fl-rest { margin-block: -8px -10px; } .fl-in[open] { margin-bottom: 0; } .fl-in > summary { display: flex; align-items: center; } .fl-in > summary::before { content: '▸'; width: 18px; } .fl-in[open] > summary::before { content: '▾'; } .fl-round { margin-block: 0 !important; } .fl-round > summary { min-height: 44px; } }
</style>
