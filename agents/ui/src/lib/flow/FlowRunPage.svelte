<!-- A run on a phone: its bar says how it goes, the strip of the run's own scheme what each step did, and right under it stands the step that matters now — the one
     that waits, fell or works; once the run is done, the last answer. Where that one waits for the owner or fell and has no room under the strip, the page opens at
     it: the strip is over it, a pull down away. A step the owner has pressed stays until he presses the bar; one whose "What came in" he has unfolded, while others
     work. `{flow, runs}` is the page of all runs. The settings of a step come over it. With the steps as a list ("⋯") the same stands under the row of the step
     (FlowSteps.svelte). -->
<script lang="ts">
  import { tick, untrack } from 'svelte';
  import Icon from '../Icon.svelte';
  import { t } from '../i18n';
  import { menu } from '../menu.svelte';
  import { holdPresses, stepName } from '../flowsLite';
  import { flows, type OpenFlow } from './open.svelte';
  import { stepOf } from './graph';
  import { nav } from './nav.svelte';
  import { pressed } from './press';
  import { callWords, headBits, headWords, ringTone, ringWords, toneOf } from './say';
  import { steady } from './steady';
  import FlowSteps from './FlowSteps.svelte';
  import FlowStrip from './FlowStrip.svelte';
  import { laidItem } from './FlowWindows.svelte';
  import RingWindow from './RingWindow.svelte';
  import RunList from './RunList.svelte';
  import StepIcon from './StepIcon.svelte';
  import StepPage from './StepPage.svelte';
  import StepRun from './StepRun.svelte';
  let { f }: { f: OpenFlow } = $props();

  const at = $derived(nav.at), name = $derived(f.row?.name ?? ''), list = $derived(flows.laid === 'list');
  const run = $derived(at.runs && !at.run ? null : f.run), graph = $derived(run ? f.runGraph : null);
  const going = $derived(!!run?.open && run.state !== 'failed');
  const own = $derived(!run ? '' : list ? f.calls : f.teller);
  const picked = $derived(at.step && graph && stepOf(graph, at.step) ? at.step : '');
  /** The step whose "What came in" the owner has unfolded under the strip, with the number of its run: it stays there while other steps work. What waits for him or
  fell, an answer and the bar take its place. */
  let read = $state('');
  const kept = $derived.by((): string => { const r = run, s = read; return r && s.startsWith(`${r.n}|`) && r.state !== 'waiting' && r.state !== 'failed' ? s.slice(`${r.n}|`.length) : ''; });
  const id = $derived(picked || kept || own), step = $derived(id && graph ? stepOf(graph, id) : null);
  /** the frame of the chosen card: the one the owner has pressed, or the one told of when nothing else marks it — a step that works, waits or fell has its ring */
  const marked = $derived(picked || (id && !['work', 'wait', 'fail'].includes(f.look(id).tone) ? id : null));
  /** The step that waits for the owner or fell while another row of the list is open, or none: over the list an orange or a red row leads to it. (On the strip its card has a ring, and stands there open) */
  const call = $derived.by((): string => { const s = strip, id = own, on = list && !!run?.open, st = id ? f.stepRun(id)?.state ?? '' : ''; return on && s && 'opened' in s && ['waiting', 'failed', 'stopped'].includes(st) && s.opened() !== id ? id : ''; });
  /** the scheme has changed since the run began: the edits count for the next one — or this one is over, and only to be looked at */
  const older = $derived(!!run && !!graph && !!f.graph && (run.open ? f.older : !f.asRun));

  let strip = $state<ReturnType<typeof FlowStrip> | ReturnType<typeof FlowSteps> | null>(null), body = $state<HTMLElement | null>(null), what = $state<HTMLElement | null>(null);
  // the strip begins at the step that is told of, whatever was touched before; then it goes with the run while that is followed
  // (`drawn`, not the scheme itself: that is another object at every read of the run, and each would move the page. A question that is read has the page: the strip goes on by itself then)
  let shown = 0; const drawn = $derived(!!graph);
  $effect(() => { const to = id, on = f.follow, s = strip, n = run?.n ?? 0, there = drawn, cards = !list; if (to && s && there && cards && (on || shown !== n)) untrack(() => { (s as ReturnType<typeof FlowStrip>).show(to, shown === n ? 'smooth' : 'auto', !wants); shown = n; }); });
  // What waits for the owner is read at once: where the question with its text and its buttons has no room under the strip, the page is scrolled to it. The text comes a moment after the state: the place is
  // found anew till then — and no more once the owner has touched the page.
  let sect = $state<HTMLElement | null>(null), hand = false, sought = '';
  const wants = $derived(run && !picked && (run.state === 'waiting' || run.state === 'failed') ? `${run.n}|${run.state}|${run.since}` : '');
  function seek() { const b = body, s = sect; if (!b || !s || hand || !wants) return; const p = b.getBoundingClientRect(), r = s.getBoundingClientRect(), top = b.scrollTop + r.top - p.top - 6; b.scrollTop = top + r.height + 12 > b.clientHeight ? top : 0; }
  // (…and for a moment what has come so takes no press: the finger was on its way to "Open the chat" of the step
  // before)
  $effect(() => { const as = wants, s = sect; untrack(() => { if (as && as !== sought) { hand = false; holdPresses(true); } sought = as; }); if (!as || !s) return; const ro = new ResizeObserver(seek); ro.observe(s); if (body) ro.observe(body); return () => ro.disconnect(); });
  function held(box: HTMLElement) { const on = () => { hand = true; }; for (const e of ['touchstart', 'wheel', 'pointerdown', 'keydown']) box.addEventListener(e, on, { passive: true }); }
  function press(to: string) { f.follow = false; if (to !== at.step) nav.to({ flow: f.id, ...(at.runs ? { runs: true } : {}), run: run!.n, step: to }, 'swap'); }
  const bare_ = () => { const { step: _step, form: _form, ...rest } = nav.at; return rest; };
  /** the bar: to the step the run stands at, and with the run again */
  function again() { if (!run) return; hand = true; read = ''; if (at.step) nav.to(bare_(), 'swap'); f.follow = true; if (own) strip?.find(own); }
  /** an answer went through: the page goes on with the run, and the eye and the keyboard are at the first line of what stands there now */
  function answered() { read = ''; if (nav.at.step) nav.to(bare_(), 'swap'); if (list) return; void tick().then(() => { body?.scrollTo({ top: 0 }); what?.focus({ preventScroll: true }); }); }
  /** the open row of the list was pressed again */
  function shut() { f.follow = false; if (nav.at.step) nav.to(bare_(), 'swap'); }
  /** (the other look begins as the page does: at the step that is told of, whatever was touched before) */
  const more = (e: MouseEvent) => { e.stopPropagation(); menu.show(e.currentTarget as HTMLElement, [laidItem(() => { read = ''; shown = 0; sought = ''; hand = false; body?.scrollTo({ top: 0 }); })]); };
  const stop = () => { if (run?.open && window.confirm(t('fl.a.stopAsk', { n: run.n }))) void f.stop(run.n); };
  const lost = $derived(f.runGone ? t('fl.rl.gone') : f.shown.err || f.err), old = $derived(!!graph);
  const tone = $derived(run ? toneOf(run) : 'rest');
  /** the arrow back whose two fields are open: they are of the next run, and one that is over is only looked at */
  let ring = $state(''); const openRing = $derived(f.past || f.locked ? undefined : (key: string) => { ring = key; });
  /** the settings are of the scheme as it is now: a run that is over does not take them, a step that was deleted has none */
  const form = $derived(at.form && at.step ? at.step : '');
</script>

<main class="main flows-main fl-runpage" data-flow-page={run || at.run ? 'run' : 'runs'}>
  <div class="fl-under" inert={!!form}>
    <div class="top fl-top">
      <button class="icon ghost" aria-label={t('fl.up')} title={t('fl.up')} data-flow-back onclick={nav.up}><Icon name="chevronLeft" /></button>
      {#if run}
        <button class="ghost fl-two" data-flow-head data-tone={tone} onclick={again}><h1 class="ell">{name}</h1><span class="fl-how fl-bits">{#each headBits(run, f.ws) as w}<span class="ell">{w}</span>{/each}</span></button><span class="sp"></span>
        {#if going}<button class="icon danger" aria-label={t('fl.a.stop')} title={t('fl.a.stop')} data-flow-stop aria-disabled={!!f.busy || undefined} onclick={stop}>{#if f.busy === 'stop'}<i class="fl-spin"></i>{:else}<Icon name="square" />{/if}</button>{/if}
        {#if graph}<button class="icon ghost" aria-label={t('sec.more')} title={t('sec.more')} aria-haspopup="menu" data-flow-more onclick={more}><Icon name="more" /></button>{/if}
      {:else}<div class="fl-two"><h1 class="ell">{at.run ? t('fl.run', { n: at.run }) : t('fl.runs')}</h1><span class="ell fl-how">{name}</span></div>{/if}
    </div>
    <!-- (a list is long: what has to be heard wherever it is scrolled stands over it, not in it) -->
    {#if list}<div class="fl-lines" use:steady={() => body}>{@render lines()}</div>{/if}
    <div class="fl-body" data-following="false" bind:this={body} use:held>
      {#if !list}{@render lines()}{/if}
      {#if !run && !at.run}<div class="fl-all"><RunList {f} onrun={(n) => nav.to({ flow: f.id, run: n })} mark={false} /></div>
      {:else if graph && run}
        {#if list}<FlowSteps bind:this={strip} {f} {graph} mode="run" label={t('fl.c.canvas', { name })} told={own} {picked} onstep={press} onhand={() => { f.follow = false; }} onshut={shut} onform={nav.form.bind(nav)} onanswer={answered} onring={openRing} />
        {:else}
          <FlowStrip bind:this={strip} {graph} mode="run" ws={f.ws} label={t('fl.c.canvas', { name })} sel={marked} look={(x) => f.look(x)} fault={() => ''} onstep={press} onhand={() => { f.follow = false; }} ring={(a) => ({ words: ringWords(f, a), tone: ringTone(f, a) })} onring={openRing} />
          {#if step}
            <!-- (keyed by the step: what was typed or unfolded at one is not carried to the next) -->
            {#key `${run.n}|${step.id}`}
              {@const look = f.look(step.id)}
              <section class="card-s fl-what" bind:this={sect} data-flow-what={step.id} data-tone={look.tone} aria-label={stepName(step)}>
                <h2 tabindex="-1" bind:this={what}><StepIcon s={step} ws={f.ws} size="m" px={24} /><span>{stepName(step)}</span></h2>
                <StepRun {f} id={step.id} bare onform={f.past || !f.graph || !stepOf(f.graph, step.id) ? undefined : () => nav.form(step.id)} onanswer={answered} onread={() => { read = `${run.n}|${step.id}`; }} />
              </section>
            {/key}
          {:else}<p class="fl-note">{t('fl.o.pick')}</p>{/if}
        {/if}
      {:else if run?.state === 'skipped' || run?.state === 'queued'}<p class="fl-skipped" data-tone="skip">{headWords(run, f.ws)}</p>
      {:else if !lost}<p class="fl-note" role="status">{t('common.loading')}</p>{/if}
    </div>
  </div>
  {#if form}<StepPage {f} id={form} split="" onclose={nav.up} />{/if}
</main>
{#if ring}<RingWindow {f} arrow={ring} onclose={() => { ring = ''; }} />{/if}

<!-- a refusal, a run that could not be read, one that goes by the scheme from before -->
{#snippet lines()}
  {#if f.said && !f.said.step}<div class="fl-no" role="alert"><span>{f.said.words}</span><button class="icon ghost" aria-label={t('common.close')} onclick={() => f.unsay()}><Icon name="x" size="s" /></button></div>{/if}
  {#if lost && (at.run || run)}<div class="load-warning fl-lost" role="alert"><span>{f.runGone ? lost : t(old ? 'fl.list.old' : 'fl.o.failed', { why: lost })}</span>{#if !f.runGone}<button class="sm" onclick={() => f.again()}>{t('common.retry')}</button>{/if}</div>{/if}
  {#if call}<div class="card-s fl-lead" role="button" tabindex="0" data-flow-call={call} data-tone={f.stepRun(call)?.state === 'waiting' ? 'wait' : 'fail'} onclick={again} onkeydown={pressed(again)}><i class="dot {f.stepRun(call)?.state === 'waiting' ? 'waiting' : 'failed'}"></i><span class="fl-lead-w">{callWords(f, call)}</span><Icon name="chevR" size="s" /></div>{/if}
  {#if older}<p class="fl-note" class:warn={run?.open} data-older={run?.open ? '' : undefined}>{t(run?.open ? 'fl.o.rev' : 'fl.past.note')}</p>{/if}
{/snippet}

<style>
  .fl-runpage { position: relative; }
  .fl-under { flex: 1; min-height: 0; min-width: 0; display: flex; flex-direction: column; } .fl-lines { flex: none; } .fl-lines > .fl-lead { margin-top: 8px; }
  .fl-top > .fl-two { flex: 0 1 auto; min-width: 0; height: 36px; min-height: 36px !important; padding: 0 6px; margin-left: -4px; display: grid; grid-template-columns: minmax(0, 1fr); gap: 0; align-content: center; justify-items: start; text-align: left; border: 0; border-radius: var(--r-1); color: var(--fg-1); }
  /* (two buttons at its right: on the narrowest phone the words need every pixel) */
  @media (max-width: 359.9px) { .fl-runpage .fl-top { gap: 2px; } .fl-top > .fl-two { padding: 0 4px; margin-left: 0; } }
  .fl-two h1 { max-width: 100%; font-size: 15px; font-weight: 600; line-height: 19px; }
  .fl-how { max-width: 100%; font-size: 12.5px; font-weight: 400; line-height: 16px; color: var(--fg-3); font-variant-numeric: tabular-nums; } .fl-how::first-letter, .fl-bits > :first-child::first-letter { text-transform: uppercase; }
  /* (what has no room goes whole: at 320 px a sum cut to "≈ $…" says nothing — it falls to a second line, and that one is not seen) */
  .fl-bits { height: 16px; overflow: hidden; white-space: normal; } .fl-bits > span { display: inline-block; max-width: 100%; white-space: pre; vertical-align: top; }
  [data-tone="work"] > .fl-how { color: var(--accent-text); } :is([data-tone="wait"], [data-tone="pause"]) > .fl-how { color: var(--warn-text); } [data-tone="fail"] > .fl-how { color: var(--bad-text); } [data-tone="done"] > .fl-how { color: var(--ok-text); }
  .fl-lost { margin: 8px 12px 0; }
  .fl-skipped { margin: 0; padding: 16px; font-size: 14px; line-height: 20px; overflow-wrap: anywhere; } .fl-skipped::first-letter { text-transform: uppercase; }
  .fl-all { padding: 12px; }
  .fl-what { --fl-ground: var(--bg-2); margin: 4px 12px 0; padding: 12px; display: grid; grid-template-columns: minmax(0, 1fr); gap: 10px; }
  /* (an outline: in "Retro" a card has no border of its own) */
  .fl-what:is([data-tone="wait"], [data-tone="fail"]) { outline: 1.5px solid var(--warn); outline-offset: -1px; } .fl-what[data-tone="fail"] { outline-color: var(--bad); }
  .fl-what h2 { display: flex; align-items: flex-start; gap: 8px; margin: 0; font-size: 14px; font-weight: 600; line-height: 20px; outline: none; } .fl-what h2 > span { min-width: 0; overflow-wrap: anywhere; } .fl-what h2 > :global(svg) { margin-top: 2px; color: var(--fg-2); }
</style>
