<!-- The page of a workflow on the strip: its bar, when it starts, the strip, the steps that are not connected, the last runs. `split` '' — a phone, a page of a
     book: the settings of a step come over it from the right, a run has a page of its own (FlowRunPage.svelte). `below`, `beside` — an unfolded Fold with "Strip":
     what is chosen stands under the strip or beside it, and while a run is shown the strip shows what it did. With the steps as a list ("⋯") what a step did stands
     under its row, the settings and the runs where they stood. -->
<script module lang="ts">
  /** where the strip and the page of each workflow were left: out of its run they are found as they were */
  const left = new Map<string, { x: number; y: number }>();
</script>

<script lang="ts">
  import { onDestroy, onMount, tick, untrack } from 'svelte';
  import Icon from '../Icon.svelte';
  import { t } from '../i18n';
  import { menu, type MenuItem } from '../menu.svelte';
  import { actions, data } from '../state.svelte';
  import { toast } from '../toast.svelte';
  import { holdPresses, SIZE, stepName } from '../flowsLite';
  import { flows, type AddAt, type OpenFlow } from './open.svelte';
  import { stepOf } from './graph';
  import { nav } from './nav.svelte';
  import { at as moment, dotOf, headWords, iconOf, lastWords, pillWords, ringTone, ringWords, runWords, toneOf } from './say';
  import { pressed } from './press';
  import { steady } from './steady';
  import FlowOver from './FlowOver.svelte';
  import FlowSteps from './FlowSteps.svelte';
  import FlowStrip from './FlowStrip.svelte';
  import FlowWhen from './FlowWhen.svelte';
  import FlowWindows, { laidItem, moreItems, type FlowWindow } from './FlowWindows.svelte';
  import RingWindow from './RingWindow.svelte';
  import RunList from './RunList.svelte';
  import StepPage from './StepPage.svelte';
  import StepRun from './StepRun.svelte';
  let { f, split }: { f: OpenFlow; split: '' | 'below' | 'beside' } = $props();

  const at = $derived(nav.at), list = $derived(flows.laid === 'list');
  /** the run whose states the strip shows: beside its details only — a phone has a page for it */
  const run = $derived(split ? f.run : null);
  const graph = $derived(run ? f.runGraph ?? (f.past ? null : f.graph) : f.graph);
  const last = $derived(f.row?.last ?? null);
  /** a run that goes on or waits: "Stop" stands where "Start" was. One that has failed holds nothing: it can be started anew */
  const going = $derived(!!last?.open && last.state !== 'failed');
  /** On a Fold it opens by itself for what the run comes to — a question, a fall, the last answer —, as the page of a run on a phone has it: no place of its own, so Back leads on at once. */
  const auto = $derived.by((): string => { const id = f.opens, a = at, wide = !!split && !list; return wide && !a.step && !a.runs ? id : ''; });
  // (it stands where the finger was going: where it can be answered it takes no press for a moment — flowsLite.ts)
  $effect(() => { const id = auto; untrack(() => { if (id && f.stepRun(id)?.can.length) holdPresses(true); }); });
  /** what stands under the strip or beside it; `tells` — the step it tells of */
  const low = $derived<'' | 'form' | 'runs' | 'run'>(at.form && at.step ? 'form' : !split ? '' : at.runs ? 'runs' : (at.step || auto) && run && !list ? 'run' : ''), tells = $derived(at.step ?? auto);
  /** The row of the list the owner has opened himself. Settings that stand under the list open none — they were pressed for while nothing went —, but those of a step he was reading leave it open. */
  const picked = $derived(at.step && !(at.form && !at.run) ? at.step : '');
  /** the chosen card has a frame — and the one that is told of unasked, where its state does not mark it */
  const marked = $derived(at.step ?? (auto && !['work', 'wait', 'fail'].includes(f.look(auto).tone) ? auto : null));

  let strip = $state<ReturnType<typeof FlowStrip> | ReturnType<typeof FlowSteps> | null>(null), main = $state<HTMLElement | null>(null);
  const card = (id: string) => main?.querySelector<HTMLElement>(`[data-step="${CSS.escape(id)}"]`);
  /** so much of it is seen in the box that scrolls it: 1 — from edge to edge */
  function seen(id: string): number { if (strip && 'seen' in strip) return strip.seen(id); const c = card(id), b = c?.closest('[data-flow-strip]')?.getBoundingClientRect(), r = c?.getBoundingClientRect(); return r && b && r.width ? Math.max(0, Math.min(r.right, b.right) - Math.max(r.left, b.left)) / r.width : 0; }

  // ---- the place
  function press(id: string) {
    if (run) { f.follow = false; f.sel = id; return nav.to({ flow: f.id, run: run.n, step: id }, at.step ? 'swap' : 'push'); }
    if (!f.locked) form(id);
  }
  function form(id: string) { f.sel = id; nav.to({ flow: f.id, step: id, form: true }, at.step ? 'swap' : 'push'); }
  /** A run out of the list. On a phone each is a page; beside the list the open one, and the one that ended here, is on the strip already — while the scheme is the one it ran with —, another takes its
   *  place there. */
  function pick(n: number) { f.follow = true; if (split && (f.openRun?.n === n || (!f.past && f.run?.n === n && f.asRun))) { f.bring(); if (at.run || at.runs) nav.out(); return; } nav.to({ flow: f.id, run: n }, split && (at.run || at.runs) ? 'swap' : 'push'); }
  const runs = () => nav.to({ flow: f.id, runs: true }, split && at.step ? 'swap' : 'push');
  function add(where: AddAt) { nav.addAt = where; nav.to({ flow: f.id, add: true }); }
  // a new step, a copy: the strip has it in the middle by the time its settings are left. What is chosen beside the strip is brought into sight when it is not whole there; the list is moved for no other reason,
  // and while it shows a run it goes with that
  let had: Set<string> | null = null;
  $effect(() => { const id = at.step, ids = graph?.steps.map((s) => s.id).join(' ') ?? '', s = strip, wide = !!split; untrack(() => {
    const now = new Set(ids.split(' ')), fresh = !!id && !!had && !had.has(id) && now.has(id); had = now; if (!id || !s || !now.has(id)) return;
    if (list ? (fresh || (wide && !run)) && seen(id) < 1 : fresh || (wide && seen(id) < 1)) s.show(id, wide ? 'smooth' : 'auto');
  }); });
  // a page closed: the card it was opened from is in sight — "Earlier" and "Later" may have moved it —, and the keyboard is at it. In the list it has a frame for a
  // moment: two rows of a copy look the same, and one that was moved stands elsewhere
  let from = '';
  $effect(() => { const id = low === 'form' || low === 'run' ? at.step ?? '' : ''; untrack(() => { const was = from; from = id; if (was && !id) void tick().then(() => { if (seen(was) < (list && !run ? 1 : .5)) strip?.show(was, 'auto'); if (strip && 'mark' in strip) strip.mark(was); if (document.activeElement === document.body || !document.activeElement) card(was)?.focus({ preventScroll: true }); }); }); });
  // the strip begins at the step the run it shows stands at, and goes with it until the owner touches it
  let shown = 0; const drawn = $derived(!!graph);
  $effect(() => { const id = run?.step?.id ?? '', n = run?.n ?? 0, on = f.follow, s = strip, there = drawn, cards = !list; if (id && s && there && cards && (on || shown !== n)) untrack(() => { s.show(id, shown === n ? 'smooth' : 'auto'); shown = n; }); });
  let body = $state<HTMLElement | null>(null); const box = () => body?.querySelector<HTMLElement>('[data-flow-strip]') ?? null;
  const place_ = () => (list ? `${f.id}|list` : f.id), keep = () => { if (body && !run) left.set(place_(), { x: box()?.scrollLeft ?? 0, y: body.scrollTop }); };
  // (opened anew it begins where something is missing: "Start" in the middle of an empty page says nothing of what is to be done)
  onMount(() => { const was = left.get(place_()), id = nav.at.step ?? (was ? null : f.sel ?? (f.openRun ? null : f.block?.step ?? null)), b = box(); if (split && (f.run?.step || (list && run))) return; if (was && body) { if (b) b.scrollLeft = was.x; body.scrollTop = was.y; } if (id && seen(id) < 1) strip?.show(id, 'auto'); });

  // ---- the bar
  let naming = $state(false), typed = '';
  function rename() { if (!naming) return; naming = false; f.patch({ name: typed }); }
  const focused = (el: HTMLInputElement) => { typed = el.value; el.focus(); el.select(); };
  /** the page is on the screen: what a command answers after it was left does not bring the owner back. (A name that is being written when it is left is kept: the field has no time to be left first) */
  let here = true; onDestroy(() => { here = false; rename(); });
  async function start() {
    const b = f.block;
    // (the settings of the step say it over the very field that is missing)
    if (b) { if (b.step && f.locked !== 'odd') form(b.step); else toast(b.words, 'info', b.ws ? { label: t('ask.start'), run: () => void actions.startWorkspace(f.ws) } : undefined); return; }
    if (f.undone && last && !window.confirm(t('fl.a.startAsk', { n: last.n }))) return;
    // (beside the list of the runs, on a run of before: the strip is free for the new one. The run opens in the list itself: the settings that stand under it are left, as after "Retry")
    if (split && (at.run || at.runs || (list && at.step))) nav.out();
    const was = nav.at; if (await f.start()) { const n = f.run?.n; if (n && !split && here && nav.at === was) nav.to({ flow: f.id, run: n }); }
  }
  const stop = () => { if (last?.open && window.confirm(t('fl.a.stopAsk', { n: last.n }))) void f.stop(last.n); };
  let win = $state<FlowWindow | null>(null);
  /** the arrow back whose two fields are open; of a run of before there is nothing to set */
  let ring = $state(''); const openRing = $derived(f.locked ? undefined : (key: string) => { ring = key; });
  /** The pill of an unfolded Fold: the run is on the strip again, which goes to its step and with it, and what it has to say stands under it. At rest it is the last run's: that one comes onto the strip. */
  function pill() {
    const last_ = f.lastRun, r = f.openRun ?? f.run ?? last_; if (!r) return; if (r.state === 'skipped') return runs();
    if (r === last_) { f.follow = true; nav.to({ flow: f.id, run: r.n }, at.step || at.runs ? 'swap' : 'push'); f.unshut(); return; }
    if (f.past || at.step || at.runs) nav.out(); f.bring(); f.unshut(); void tick().then(() => { const id = list ? f.calls : r.step?.id ?? f.teller; if (id) strip?.find(id); });
  }
  /** (a run of before that had ended here: it would stand on the strip again, on its own scheme) */
  const toScheme = () => { if (!f.past) return f.hide(); f.clear(); f.bring(); nav.out(); };
  /** the run the pill of a Fold tells of: the open one, on the strip or not, else the one that ended here; at rest the last one there was */
  const told = $derived(split ? f.openRun ?? (f.past ? null : run) : null), quiet = $derived(split && !told && !f.past && !f.block ? f.lastRun : null);
  /** why it cannot start, over the strip: a press leads where that is put right. (An open run has the row for itself) */
  const why = $derived(last?.open || f.past ? null : f.block);
  function mend() { const b = f.block; if (b?.step) { if (f.locked !== 'odd') form(b.step); } else if (b?.ws) void actions.startWorkspace(f.ws); }
  /** An answer went through: there is nothing left to do here; what the run comes to next opens by itself. */
  function answered() { if (nav.at.step) nav.up(); if (!f.run?.open) f.shut(); }
  function shut() { if (low === 'run') f.shut(); if (at.step || at.runs) nav.up(); }
  /** The open row of the list was pressed again: nothing opens in its place by itself. */
  function shutRow() { f.follow = false; if (at.step) nav.up(); }
  /** the other look of the strip has the same step in sight: the one that stood in the middle of this one — which begins where that one began */
  function turned(id: string) { if (run || !id) return; void tick().then(() => strip?.show(id, 'auto')); }
  function amid(): string {
    const b = (list ? body : box())?.getBoundingClientRect(); if (!b || (list ? body!.scrollTop : box()!.scrollLeft) < 8) return ''; const off = (e: Element) => { const r = e.getBoundingClientRect(); return Math.abs(list ? r.top + r.bottom - b.top - b.bottom : r.left + r.right - b.left - b.right); };
    return [...(main?.querySelectorAll<HTMLElement>('.fl-body [data-step]') ?? [])].sort((p, q) => off(p) - off(q))[0]?.dataset.step ?? '';
  }
  /** (the runs: the head of a Fold has no button for them, and on a phone they stand under a list that may be five screens long. "Strip" has none for "Redo" — the canvas has it in its bar) */
  function more(e: MouseEvent) {
    e.stopPropagation(); const mid = amid(), laid = graph ? [laidItem(() => turned(mid))] : [], own: MenuItem[] = [{ icon: 'repeat', label: t('fl.runs'), hint: String(f.row?.runs ?? 0), on: runs }, ...laid, ...(split ? [{ icon: 'redo', label: t('fl.redo'), on: () => void f.redo(), disabled: !f.canRedo }] : [])];
    menu.show(e.currentTarget as HTMLElement, [...own, ...moreItems(f, (w) => { win = w; })]);
  }
  const place = $derived([f.row?.workspace, f.row?.dir].filter(Boolean).join(' · '));
  const name = $derived(f.row?.name ?? '');
  const chosen = $derived(tells && graph ? stepOf(graph, tells) : null);
  /** a page stands over this one */
  const covered = $derived(!split && !!low);
</script>

<main class="main flows-main fl-phone" data-flow-page={split ? 'strip' : 'phone'} data-split={split || undefined} bind:this={main}>
  <div class="top fl-top" inert={covered}>
    <button class="icon ghost" aria-label={t('fl.back')} title={t('fl.back')} data-flow-back onclick={nav.up}><Icon name="chevronLeft" /></button>
    {#if naming}<input class="fl-name" type="text" enterkeyhint="done" autocomplete="off" maxlength={SIZE.name} value={name} aria-label={t('fl.name')} use:focused oninput={(e) => { typed = e.currentTarget.value; }} onblur={rename} onkeydown={(e) => { if (e.key === 'Enter' && !e.isComposing) { e.preventDefault(); e.currentTarget.blur(); } else if (e.key === 'Escape') { e.stopPropagation(); naming = false; } }} />
    {:else}
      <button class="ghost fl-name" data-flow-name title={name} onclick={() => { naming = true; }}><h1 class="ell">{name}</h1></button><span class="sp"></span>
      <button class="icon ghost" aria-label={t('fl.undo')} title={t('fl.undo')} data-flow-undo disabled={!f.canUndo} onclick={() => f.undo()}><Icon name="undo" /></button>
      {#if split}<div class="seg fl-view" role="group" aria-label={t('fl.view')}><button aria-pressed={false} data-view="canvas" onclick={() => flows.choose('canvas')}>{t('fl.view.canvas')}</button><button class="active" aria-pressed={true} data-view="strip">{t(list ? 'fl.view.list' : 'fl.view.strip')}</button></div>
      {:else}{@render act()}{/if}
    {/if}
    <button class="icon ghost" aria-label={t('sec.more')} title={t('sec.more')} aria-haspopup="menu" data-flow-more onclick={more}><Icon name="more" /></button>
    {#if split && !naming}{@render act()}{/if}
  </div>
  <!-- (a list is long: what has to be heard wherever it is scrolled stands over it, not in it) -->
  {#if split}<div class="fl-lines" use:steady={() => (list ? body : null)}>{@render lines()}</div>{:else if list}<div class="fl-lines fl-over-list" inert={covered} use:steady={() => body}>{@render no()}{@render unsaved()}{@render goes()}</div>{/if}
  <div class="fl-stage">
    <div class="fl-body" inert={covered} bind:this={body} onscrollcapture={keep}>
      {#if !split}{#if !list}{@render no()}{/if}{@render when()}{#if !list}{@render unsaved()}{@render goes()}{/if}{@render cannot()}{/if}
      {#if graph && list}<FlowSteps bind:this={strip} {f} {graph} mode={run ? 'run' : 'edit'} label={t('fl.c.canvas', { name })} sel={split && at.form ? at.step ?? null : null} told={f.shutNow ? '' : f.calls} {picked} onstep={press} onadd={run || f.locked ? undefined : add} onhand={() => { f.follow = false; }} onshut={shutRow} onform={nav.form.bind(nav)} onanswer={answered} onring={openRing} />
      {:else if graph}<FlowStrip bind:this={strip} {graph} mode={run ? 'run' : 'edit'} ws={f.ws} label={t('fl.c.canvas', { name })} sel={split ? marked : null} look={(id) => f.look(id)} fault={(id) => f.fault(id)} onstep={press} onadd={run || f.locked ? undefined : add} onhand={() => { f.follow = false; }} ring={(a) => ({ words: ringWords(f, a), tone: ringTone(f, a) })} onring={openRing} />{/if}
      <!-- (on a Fold not beside what is told of: the pill has said the same, and the place is the strip's) -->
      {#if !(split && low)}<section class="fl-runs"><h2 class="h-sec">{t('fl.runs')}</h2><RunList {f} limit={3} onrun={pick} onall={runs} mark={!!split} /></section>{/if}
    </div>
    <!-- (one place for both: a page over all of it on a phone, a part of the stage on a Fold — unfolded in the middle of an edit, the field that is typed in stays the same one) -->
    {#if low === 'form'}<StepPage {f} id={at.step!} {split} onclose={nav.up} />
    {:else if low === 'runs'}<FlowOver {split} icon="repeat" title={t('fl.runs')} onclose={nav.up}><RunList {f} onrun={pick} /></FlowOver>
    {:else if low === 'run' && chosen}{#key chosen.id}<FlowOver {split} icon={iconOf(chosen)} title={stepName(chosen)} onclose={shut}><StepRun {f} id={chosen.id} bare onform={f.past || !f.graph || !stepOf(f.graph, chosen.id) ? undefined : () => nav.form(chosen.id)} onanswer={answered} /></FlowOver>{/key}{/if}
  </div>
</main>
{#if win}<FlowWindows {f} what={win} onclose={() => { win = null; }} />{/if}
{#if ring}<RingWindow {f} arrow={ring} onclose={() => { ring = ''; }} />{/if}

{#snippet mark(tone: ReturnType<typeof toneOf>)}{#if tone === 'pause'}<Icon name="pause" size="s" />{:else}<i class="dot {dotOf(tone)}"></i>{/if}{/snippet}

<!-- what stands under the bar: a refusal, why nothing can be edited; when it starts — or, on a Fold, the run that is shown —; what is not saved -->
{#snippet no()}
  {#if f.said && !f.said.step}<div class="fl-no" role="alert"><span>{f.said.words}</span><button class="icon ghost" aria-label={t('common.close')} onclick={() => f.unsay()}><Icon name="x" size="s" /></button></div>{/if}
  {#if f.locked === 'odd'}<p class="fl-note warn">{t('fl.odd')}</p>{/if}
{/snippet}
{#snippet when()}<div class="fl-sub"><span class="fl-ws">{f.ws}</span><i class="fl-dot" aria-hidden="true">·</i><div class="fl-when"><FlowWhen {f} narrow beside={why?.words ?? ''} /></div></div>{/snippet}
{#snippet lines()}
  {@render no()}
  <div class="fl-sub">
    {#if told}
      <div class="fl-pill" role="button" tabindex="0" data-flow-pill="run" data-tone={toneOf(told)} onclick={pill} onkeydown={pressed(pill)}>{@render mark(toneOf(told))}<span class="ell">{pillWords(f)}</span></div>{#if run && !f.past}<button class="ghost sm" data-flow-hide onclick={toScheme}>{t('fl.past.back')}</button>{/if}
    {:else}
      {#if why}<div class="fl-pill" role="button" tabindex="0" data-flow-pill="block" data-tone="block" title={why.words} onclick={mend} onkeydown={pressed(mend)}><span class="ell">{why.words}</span></div>
      {:else}{#if quiet}<div class="fl-pill" role="button" tabindex="0" data-flow-pill="last" data-tone="none" onclick={pill} onkeydown={pressed(pill)}>{@render mark(toneOf(quiet))}<span class="ell">{lastWords(quiet, f.ws)}</span></div>{/if}<button class="ghost fl-place" title={place} data-flow-place onclick={() => { win = 'dir'; }}><span class="ell">{place}</span></button>{/if}
      <div class="fl-when own"><FlowWhen {f} narrow beside={why?.words ?? ''} /></div>
    {/if}
  </div>
  {#if f.past}
    <div class="fl-past" data-flow-past data-tone={run ? toneOf(run) : undefined}>
      <span>{#if f.runGone}{t('fl.rl.gone')}{:else if run?.state === 'skipped'}{headWords(run, f.ws)}{:else if run}{@const w = runWords(run, f.ws)}<b>{t('fl.run', { n: run.n })}</b>{' · '}{moment(run.started_at)}{' · '}<span class="fl-tone">{w.word}</span>{w.more ? ` · ${w.more}` : ''}<span class="fl-dim">{` · ${t('fl.past.note')}`}</span>{:else}{f.shown.err || t('common.loading')}{/if}</span>
      {#if f.shown.err && !f.runGone}<button class="sm" onclick={() => f.again()}>{t('common.retry')}</button>{/if}<button class="sm" data-flow-hide onclick={toScheme}>{f.openRun ? t('fl.past.toRun', { n: f.openRun.n }) : t('fl.past.back')}</button>
    </div>
  {:else if run && f.older}<div class="fl-past fl-warn" role="note" data-older><span>{t('fl.o.rev')}</span></div>{/if}
  {#if f.shown.err && !f.past && told}<div class="fl-past" role="alert" data-run-old><span>{t('fl.list.old', { why: f.shown.err })}</span><button class="sm" onclick={() => f.again()}>{t('common.retry')}</button></div>{/if}
  {@render unsaved()}
{/snippet}
<!-- (that a save is on its way is not told here: the strip would jump at every edit) -->
{#snippet unsaved()}{#if f.unsavedWords}<p class="fl-note warn" role="status" data-flow-saving>{f.unsavedWords}</p>{/if}{/snippet}

<!-- the open run -->
{#snippet goes()}
  {#if last?.open}
    {@const n = last.n}
    <div class="card-s fl-lead" role="button" tabindex="0" data-flow-run={n} data-tone={toneOf(last)} onclick={() => nav.to({ flow: f.id, run: n })} onkeydown={pressed(() => nav.to({ flow: f.id, run: n }))}>{@render mark(toneOf(last))}<span class="fl-lead-w">{pillWords(f)}</span><Icon name="chevR" size="s" /></div>
    {#if f.older}<p class="fl-note warn" role="note" data-older>{t('fl.o.rev')}</p>{/if}
  {/if}
{/snippet}
<!-- …or why none can be started -->
{#snippet cannot()}
  {#if why}
    {#if why.step || why.ws}<div class="card-s fl-lead" role="button" tabindex="0" data-flow-why data-tone="wait" title={why.ws ? t('ask.start') : undefined} onclick={mend} onkeydown={pressed(mend)}><Icon name="alert" size="s" /><span class="fl-lead-w">{why.words}</span>{#if why.ws && data.startingOf(f.ws)}<i class="fl-spin"></i>{:else}<Icon name={why.ws ? 'play' : 'chevR'} size="s" />{/if}</div>
    {:else}<div class="card-s fl-lead fl-still" role="note" data-flow-why data-tone="wait"><Icon name="alert" size="s" /><span class="fl-lead-w">{why.words}</span></div>{/if}
  {/if}
{/snippet}

{#snippet act()}
  {#if going && f.past}{:else if going}<button class="icon danger" aria-label={t('fl.a.stop')} title={t('fl.a.stop')} data-flow-stop aria-disabled={!!f.busy || undefined} onclick={stop}>{#if f.busy === 'stop'}<i class="fl-spin"></i>{:else}<Icon name="square" size={split ? 's' : 'm'} />{/if}</button>
  {:else}{@const word = t(f.undone ? 'fl.startOver' : 'fl.start')}<button class="icon" class:primary={!f.undone} class:off={!!f.block} aria-label={word} title={f.block?.words || word} data-flow-start aria-disabled={!!f.block || !!f.busy || undefined} onclick={() => void start()}>{#if f.busy === 'start' || (f.block?.ws && data.startingOf(f.ws))}<i class="fl-spin"></i>{:else}<Icon name="play" size={split ? 's' : 'm'} />{/if}</button>{/if}
{/snippet}

<style>
  .fl-phone { position: relative; }
  .fl-stage { flex: 1; min-width: 0; min-height: 0; display: flex; flex-direction: column; } .fl-lines { flex: none; } .fl-over-list > :global(:first-child) { margin-top: 8px; } .fl-over-list > :global(* + .fl-lead) { margin-top: 6px; }
  .fl-top > .fl-name { flex: 0 1 auto; min-width: 0; justify-content: flex-start; padding: 0 6px; color: var(--fg-1); } .fl-name h1 { font-size: 15px; font-weight: 600; }
  .fl-top > input.fl-name { flex: 1 1 0; height: 34px; min-height: 34px !important; font-weight: 600; }
  .fl-top button.primary.off { background: var(--bg-3); color: var(--fg-3); border-color: var(--line-2); }
  .fl-sub { display: flex; align-items: center; gap: 6px; min-height: 44px; padding: 0 12px; font-size: 13px; color: var(--fg-2); }
  .fl-ws { flex: 0 1 auto; min-width: 48px; max-width: 45%; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; font-weight: 600; } .fl-dot { flex: none; font-style: normal; color: var(--fg-3); }
  .fl-when { flex: 1 1 0; min-width: 0; } .fl-when.own { flex: 0 1 auto; }
  .fl-top > .danger { border-color: color-mix(in srgb, var(--bad) 45%, transparent); }
  .fl-runs { margin-top: 12px; padding: 0 12px; } .fl-runs .h-sec { margin-bottom: 6px; }

  /* ---- an unfolded Fold: the strip above, what is chosen under it — or beside it on a low screen */
  /* (its head and what stands under it are drawn as the canvas has them — FlowBoard.svelte —: the switch "Canvas | Strip" moves
  nothing) */
  .fl-phone[data-split] .fl-name h1 { font-size: 14px; }
  .fl-phone[data-split] .fl-sub { height: 36px; min-height: 0; justify-content: space-between; gap: 8px; padding: 0 8px; border-bottom: 1px solid var(--line-1); background: var(--bg-1); }
  .fl-sub .fl-place { flex: 0 1 auto; min-width: 0; padding: 0 6px; font-size: 12.5px; line-height: 16px; font-weight: 400; color: var(--fg-3); } @media (pointer: coarse) { .fl-sub button { position: relative; height: 28px; min-height: 28px !important; } .fl-sub button::after { content: ''; position: absolute; inset: -8px 0; } }
  .fl-past { display: flex; align-items: center; gap: 12px; min-height: 40px; padding: 5px 14px; font-size: 12.5px; line-height: 17px; color: var(--fg-2); background: var(--bg-1); border-bottom: 1px solid var(--line-1); } .fl-past > span { flex: 1 1 auto; min-width: 0; overflow-wrap: anywhere; } .fl-past > button { flex: none; } @media (pointer: coarse) { .fl-past > button { position: relative; height: 28px; min-height: 28px !important; } .fl-past > button::after { content: ''; position: absolute; inset: -8px 0; } } .fl-past b { font-weight: 600; color: var(--fg-1); } .fl-dim { color: var(--fg-3); }
  .fl-past[data-tone="done"] .fl-tone { color: var(--ok-text); } .fl-past[data-tone="fail"] .fl-tone { color: var(--bad-text); } .fl-past[data-tone="work"] .fl-tone { color: var(--accent-text); } .fl-past:is([data-tone="wait"], [data-tone="pause"]) .fl-tone { color: var(--warn-text); }
  .fl-phone[data-split="beside"] > .fl-stage { flex-direction: row; } .fl-phone[data-split="beside"] .fl-body { min-width: 0; }
  .fl-phone[data-split="below"] > .fl-stage > :global(.fl-over) { flex: 0 0 max(260px, 50%); border-top: 1px solid var(--line-2); }
  .fl-phone[data-split="beside"] > .fl-stage > :global(.fl-over) { flex: 0 0 min(340px, 50%); border-left: 1px solid var(--line-2); }
  .fl-pill { position: relative; min-width: 0; height: 28px; display: flex; align-items: center; gap: 7px; padding: 0 12px; border: 1px solid var(--line-2); border-radius: 999px; font-size: 12.5px; font-weight: 500; cursor: pointer; } .fl-pill > :global(:is(svg, .dot)) { flex: none; }
  .fl-pill::after { content: ''; position: absolute; inset: -8px 0; }
  .fl-pill:is([data-tone="block"], [data-tone="none"]) { flex: 0 1 auto; } .fl-pill[data-tone="block"] { background: var(--warn-soft); color: var(--warn-text); border-color: color-mix(in srgb, var(--warn) 45%, transparent); } .fl-pill[data-flow-pill="last"] { background: transparent; font-weight: 400; } .fl-past.fl-warn { color: var(--warn-text); background: var(--warn-soft); }
  .fl-pill { color: var(--fg-2); background: var(--bg-3); } .fl-pill[data-tone="work"] { background: var(--accent-soft); color: var(--accent-text); border-color: color-mix(in srgb, var(--accent) 45%, transparent); } .fl-pill:is([data-tone="wait"], [data-tone="pause"]) { background: var(--warn-soft); color: var(--warn-text); border-color: color-mix(in srgb, var(--warn) 45%, transparent); }
  .fl-pill[data-tone="fail"] { background: var(--bad-soft); color: var(--bad-text); border-color: color-mix(in srgb, var(--bad) 45%, transparent); } .fl-pill[data-tone="done"] { background: var(--ok-soft); color: var(--ok-text); border-color: transparent; }
  /* the keyboard is up for a field under the strip: the field has all of the height, the strip is back when it is gone */
  :global(html[data-kbd]) .fl-phone[data-split]:has(.fl-stage > :global(.fl-over :is(input, textarea):focus)) :is(.fl-body, .fl-lines) { display: none; }
  :global(html[data-kbd]) .fl-phone[data-split]:has(.fl-stage > :global(.fl-over :is(input, textarea):focus)) > .fl-stage > :global(.fl-over) { flex: 1 1 0; border: 0; }
</style>
