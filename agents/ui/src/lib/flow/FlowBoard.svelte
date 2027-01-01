<!-- The workflow on the canvas: the head with its states, the canvas, and one place beside or under it — the runs, what a step did, under a finger its settings.
     From 860 px that place is the panel (`f.panel`); below, and wherever a finger works, it is a place of the page (`nav`), so the browser's Back closes it and a
     folded phone stays at it. The run is shown on the cards; the pill in the head says where it stands and leads there. -->
<script lang="ts">
  import { onMount, tick, untrack } from 'svelte';
  import Icon from '../Icon.svelte';
  import { t } from '../i18n';
  import { menu, type MenuItem } from '../menu.svelte';
  import { modelPicker } from '../modelPicker.svelte';
  import { actions, ui } from '../state.svelte';
  import { holdPresses, oneLine, SIZE, stepName, type Run } from '../flowsLite';
  import { stepOf } from './graph';
  import { nav } from './nav.svelte';
  import { pressed } from './press';
  import { flows, type AddAt, type OpenFlow } from './open.svelte';
  import { at as moment, dotOf, headWords, iconOf, lastWords, pillWords, runWords, toneOf, type Tone } from './say';
  import FlowCanvas from './FlowCanvas.svelte';
  import FlowWhen from './FlowWhen.svelte';
  import FlowWindows, { moreItems } from './FlowWindows.svelte';
  import RingWindow from './RingWindow.svelte';
  import RunList from './RunList.svelte';
  import StepForm from './StepForm.svelte';
  import StepRun from './StepRun.svelte';
  import { HEIGHT } from './stage.svelte';
  let { f, split }: { f: OpenFlow; split: 'panel' | 'below' | 'beside' } = $props();

  let canvas = $state<FlowCanvas | null>(null), told = $state(''), win = $state<'' | 'limit' | 'dir' | 'copy'>(''), /** the arrow back whose two fields are open */ ring = $state('');
  const coarse = $derived(ui.coarse), wide = $derived(split === 'panel'), here = $derived(nav.at), run = $derived(f.run), row = $derived(f.row);
  /** the panel is the page's own; else what is open is a place: `{flow, step, form}`, `{flow, run, step}`, `{flow, runs}` */
  const own = $derived(wide && !coarse);
  /** Under a finger the part opens by itself for what the run comes to — a question, a fall, the last answer —, as the page of a run on a phone has it: no place of its own, so Back leads on at once. With a
   *  mouse in a narrow window it does so when the pill is pressed (`asked`). */
  let asked = $state(false);
  const auto = $derived.by((): string => { const id = f.opens, a = here, by = coarse || asked; return by && !a.step && !a.runs ? id : ''; });
  // (it stands where the finger was going: where it can be answered it takes no press for a moment — flowsLite.ts)
  $effect(() => { const id = auto; untrack(() => { if (id && f.stepRun(id)?.can.length) holdPresses(true); }); });
  const side = $derived.by((): '' | 'runs' | 'step' | 'form' => {
    const p = f.panel, a = here, shown = !!f.run || !!a.run, finger = coarse, self = auto; if (own) return p === 'step' && !shown ? '' : p; return a.runs ? 'runs' : self ? 'step' : !a.step ? '' : !a.form ? 'step' : finger ? 'form' : '';
  });
  // (a step the run stands at may have been deleted since it began: it has no card to be chosen, the place alone names it. The pill chooses none: the panel tells of the step the run stands at)
  const sid = $derived(own ? f.sel ?? ((here.run && here.step) || (f.panel === 'step' ? f.teller : '')) : here.step ?? auto), step = $derived.by(() => { const l = [f.drawn, f.graph, f.runGraph], id = sid; return id ? l.map((g) => g && stepOf(g, id)).find(Boolean) ?? null : null; });

  // ---------- the place and the chosen card say the same
  /** …where the place names a step it is the chosen one; a step chosen while its settings are open (a copy, the next one) is the place */
  let wasPlace = '', wasSel = '', wasStep = '', tapped = '', wasOwn = untrack(() => own);
  function agree(first = false) {
    const a = nav.at, p = `${own}|${a.run ?? ''}|${a.runs ?? ''}|${a.step ?? ''}|${a.form ?? ''}`; if (a.flow !== f.id) return;
    // (the window was made narrow with the panel open: what it showed is a place there)
    if (wasOwn && !own) { const open = f.panel, r = f.run, s = f.sel; wasOwn = false; f.panel = ''; if (open === 'runs' && !a.run) return nav.to({ flow: f.id, runs: true }); if (open === 'step' && s && r) return nav.to({ flow: f.id, run: r.n, step: s }, a.run ? 'swap' : 'push'); } wasOwn = own;
    if (p !== wasPlace) {
      // (under a finger what was open is shut: the card is not chosen any more — left chosen it would lie in the middle, where the next swipe lands)
      if (coarse && wasStep && !a.step && f.sel === wasStep) f.sel = null; wasStep = a.step ?? '';
      wasPlace = p; if (a.step) f.sel = a.step; if (own) { if (a.run && a.step) f.panel = 'step'; else if (a.runs) f.panel = 'runs'; } if (a.step && !first && a.step !== tapped) void canvas?.see(a.step); tapped = '';
      // (…and wide with the runs or the settings of a step open: here they are the panel and the card itself, and an entry of theirs would be a way back that shows nothing)
      if (own && (a.runs || a.form)) nav.up();
    }
    else if (a.step && !own && f.sel && f.sel !== wasSel && f.sel !== a.step) nav.to({ ...a, step: f.sel }, 'swap'); wasSel = f.sel ?? '';
  }
  untrack(() => agree(true));
  // (a notification, an unfolded phone: the step the place names is looked for, wherever the canvas was left)
  onMount(() => { if (nav.at.step) void canvas?.see(nav.at.step); });
  $effect(() => { void here; void f.sel; void own; untrack(() => agree()); });
  // the run has left the cards (an edit, "To the scheme"): there is nothing to tell of a step any more
  $effect(() => { const none = !f.run && !here.run, on = f.panel === 'step'; if (none && on) untrack(() => { f.panel = ''; }); });

  function openStep(id: string) {
    // (a card at the edge that was pressed comes into sight whole: what is told of beside it is told of a card that is seen)
    f.sel = tapped = id; if (own) { f.panel = 'step'; void canvas?.see(id, false); if (here.run && here.step !== id) nav.to({ flow: f.id, run: here.run, step: id }, 'swap'); return; }
    const how = here.step || here.runs ? 'swap' : 'push'; if (run && run.state !== 'skipped') nav.to({ flow: f.id, run: run.n, step: id }, how); else if (coarse) nav.to({ flow: f.id, step: id, form: true }, how);
  }
  function openRuns() { if (own) f.panel = f.panel === 'runs' ? '' : 'runs'; else if (here.runs) nav.up(); else nav.to({ flow: f.id, runs: true }, here.step ? 'swap' : 'push'); }
  /** (the place of a run that is on the cards by itself goes with the panel: a way back that changes nothing) */
  function shut() { if (!own) { if (side === 'step') { f.shut(); asked = false; } if (here.step || here.runs) nav.up(); return; } f.panel = ''; if (here.run && !f.past) nav.up(); }
  /** Escape in the panel closes it, as on the pages of the phone (FlowOver.svelte) — unless a field of it has taken the key, or a menu or the window of models stands over it. */
  function leave(e: KeyboardEvent) { if (e.key !== 'Escape' || e.defaultPrevented || menu.open || modelPicker.owner) return; e.preventDefault(); e.stopPropagation(); shut(); }
  // (it has gone with the focus in it — "×", Escape, the browser's Back —: the card it told of has it again, else the canvas, and the keys go on working)
  let aside = $state<HTMLElement | null>(null), within = false, of = '';
  $effect.pre(() => { void side; within = untrack(() => !!aside?.contains(document.activeElement)); });
  $effect(() => { const now = side, id = sid; if (now) { of = now === 'runs' ? '' : id; return; } if (within) void tick().then(() => { if (!side && document.activeElement === document.body) canvas?.focus(f.sel ?? of); }); });
  /** A run out of the list: the open one, and the one that ended here, are on the cards by themselves, another is a page of its own — as is the one that ended here once another device has changed the
   *  scheme under it: its steps are seen on its own scheme alone. */
  function pickRun(n: number) { f.follow = true; if (f.openRun?.n === n || (!f.past && run?.n === n && f.asRun)) { f.bring(); if (here.run || here.runs) nav.out(); return; } nav.to({ flow: f.id, run: n }, here.run || here.runs ? 'swap' : 'push'); }
  /** "To the scheme" out of a run of before — one that had ended here would leave its marks on the cards —, "To run 4" while that one goes
  on */
  const toScheme = () => { f.clear(); f.bring(); nav.out(); };
  const toForm = () => { if (sid) nav.form(sid); };
  /** An answer went through: there is nothing left to do here, the canvas goes on with the run (`took` has set `follow`). */
  function answered(id: string) { asked = false; if (own) f.panel = ''; else if (here.step) nav.up(); if (!f.run?.open) f.shut(); if (own && here.run && !f.past) nav.up(); if (!coarse) canvas?.focus(id); }

  // ---------- a new step
  function ask(at: AddAt, el: HTMLElement) {
    if (coarse) { nav.addAt = at; nav.to({ ...nav.at, add: true }); return; }
    menu.show(el, f.offer(at).map(({ kind, why }): MenuItem => ({ icon: iconOf({ kind }), label: t(`fl.k.${kind}`), hint: why || t(`fl.add.${kind}`), disabled: !!why, on: () => add(at, kind) })));
  }
  function add(at: AddAt, kind: string) {
    // (the place of an arrow let go is meant for a card of an agent's height: its end stays where the pointer was)
    const spot = 'at' in at && at.at ? { ...at, at: { x: at.at.x, y: at.at.y + (HEIGHT.agent - (HEIGHT[kind] ?? HEIGHT.agent)) / 2 } } : at, r = f.add(spot, kind); if ('why' in r) canvas?.refuse(f.whyWords(r.why)); else void canvas?.flyTo(r.id, true, !('at' in at && at.at) && !('free' in at && at.free));
  }

  // ---------- the head
  /** where "‹" leads: out of what is open under the canvas, out of a past run, to the list */
  const back = $derived(!own && (here.step || here.runs) ? t('common.close') : here.run ? t('fl.past.back') : t('fl.back'));
  const last = $derived(row?.last ?? null), live = $derived(!!last?.open && last.state !== 'failed');
  /** a run is on the cards, an open one too: "To the scheme" takes it off them. A past run has a line of
  its own. */
  const shown = $derived(!!run && !f.past);
  const place = $derived([row?.workspace, row?.dir].filter(Boolean).join(' · '));
  /** What the pill says, the first that holds: the open run — on the cards or not —, why it cannot start, the run that is over; at rest, quietly, what came of the last one. */
  const pill = $derived.by((): { of: 'run' | 'block' | 'last'; words: string; tone: Tone | 'none' | 'block'; dot: string } | null => {
    const open = f.openRun, r = f.run, b = f.block, last = f.lastRun, on = shown, words = pillWords(f), ws = f.ws, say = (x: Run) => ({ of: 'run' as const, words, tone: toneOf(x), dot: dotOf(toneOf(x)) });
    return open ? say(open) : b ? { of: 'block', words: b.words, tone: wide ? 'none' : 'block', dot: '' } : r && on ? say(r) : last ? { of: 'last', words: lastWords(last, ws), tone: 'none', dot: dotOf(toneOf(last)) } : null;
  });
  /** where the reason can be put right: the field itself when that is what is missing */
  function lead() {
    const b = f.block; if (!b) return; const code = f.problems.find((p) => p.holds === 'start')?.code ?? ''; if (b.step) { if (coarse) { f.sel = b.step; nav.to({ flow: f.id, step: b.step, form: true }, here.step || here.runs || here.run ? 'swap' : 'push'); } else void canvas?.flyTo(b.step, ['task', 'question', 'words'].includes(code) ? code : false); } else if (b.ws) void actions.startWorkspace(f.ws);
  }
  /** The run comes onto the cards, and the view goes to its step and with it again; where it waits for the owner, fell or is over, what it has to say is opened too: the question, the reason, the last
   *  answer. A step that was deleted since the run began has no card: what it did is told all the same. */
  function pillPress() {
    const of = pill?.of; if (!of) return; if (of === 'block') return lead(); if (of === 'last') return showLast();
    const r = f.openRun ?? f.run; if (!r) return; if (f.past) nav.out(); f.bring(); const id = r.step?.id ?? '', tells = r.state === 'waiting' || r.state === 'failed' || !r.open;
    if (id && f.graph && !stepOf(f.graph, id)) return nav.to({ flow: f.id, run: r.n, step: id }, here.run || here.step || here.runs ? 'swap' : 'push');
    if (tells) tellOf(); void tick().then(() => canvas?.go());
  }
  /** what the run on the cards has to say, beside them; the owner has pressed no card: none is chosen */
  function tellOf() { f.sel = null; f.unshut(); asked = true; if (own) f.panel = 'step'; else if (!f.past && (here.step || here.runs)) nav.out(); }
  /** the newest run, that nobody saw go: on the cards, on its own scheme, with its last answer or the step that fell. (Nothing is behind one that was skipped) */
  function showLast() { const r = f.lastRun; if (!r) return; if (r.state === 'skipped') return openRuns(); f.follow = true; nav.to({ flow: f.id, run: r.n }, here.step || here.runs ? 'swap' : 'push'); tellOf(); }
  async function start() {
    if (f.busy) return; if (live) return pillPress(); if (f.block) return lead(); if (f.undone && last && !window.confirm(t('fl.a.startAsk', { n: last.n }))) return; /* (the place of a run that is over: the cards are the new one's) */ if (here.run) nav.out();
    // (what a step did in the run before has nothing to tell of the new one)
    if ((await f.start()) && f.panel === 'step') f.panel = '';
  }
  function stop() { if (last?.open && window.confirm(t('fl.a.stopAsk', { n: last.n }))) void f.stop(last.n); }
  function more(e: MouseEvent) {
    const el = e.currentTarget as HTMLElement, items: MenuItem[] = [...(wide ? [] : [{ icon: 'repeat', label: t('fl.runs'), hint: String(row?.runs ?? 0), on: openRuns }]), ...moreItems(f, (what) => (win = what))]; if (items.length) menu.show(el, items);
  }
  // (a window has no entry of its own: the browser's Back closes it first)
  $effect(() => { const on = win !== ''; if (!on) return; const close = () => { win = ''; }; nav.over = close; return () => { if (nav.over === close) nav.over = null; }; });

  // ---- the name: Enter and leaving the field save it, Escape brings the old one back
  let naming = $state(false), typed = $state('');
  function rename() { typed = row?.name ?? ''; naming = true; }
  function named(keep: boolean) { if (!naming) return; naming = false; if (keep) f.patch({ name: oneLine(typed, SIZE.name) }); }
  const field = (el: HTMLInputElement) => { void tick().then(() => { el.focus({ preventScroll: true }); el.select(); }); };
</script>

{#snippet title()}
  {#if naming}<input class="fl-nm" class:fl-free={!pill} use:field aria-label={t('fl.name')} maxlength={SIZE.name} bind:value={typed} enterkeyhint="done" autocomplete="off" spellcheck="false" onblur={() => named(true)} onkeydown={(e) => { if ((e.key === 'Enter' && !e.isComposing) || e.key === 'Escape') { e.preventDefault(); e.stopPropagation(); named(e.key === 'Enter'); } }} />
  {:else}<button type="button" class="ghost fl-nm" class:fl-free={!pill} data-flow-name title={row?.name} onclick={rename}><span class="ell">{row?.name}</span></button>{/if}
{/snippet}
{#snippet said()}
  {#if pill}<!-- (no real button: two of the schemes take the frame off the quiet ones) --><div class="fl-pill" role="button" tabindex="0" data-pill={pill.of} data-tone={pill.tone} title={pill.words} onclick={pillPress} onkeydown={pressed(pillPress)}>{#if pill.tone === 'pause'}<Icon name="pause" size="s" />{:else if pill.dot}<span class="dot {pill.dot}"></span>{/if}<span class="ell">{pill.words}</span></div>{/if}
  {#if shown}<button type="button" class="ghost sm fl-back" data-to-scheme onclick={() => f.hide()}>{t('fl.past.back')}</button>{/if}
{/snippet}
<!-- (a run of before is shown while another one goes on: "Stop" over it would stop the one that is not seen. A step that fell can still be repeated: to begin from
     the first one again, and pay for all of it once more, is the lesser way then) -->
{#snippet main_()}
  {#if live}{#if !f.past}<button type="button" class="danger fl-go" data-stop aria-label={t('fl.a.stop')} disabled={f.busy === 'stop'} onclick={stop}><Icon name="square" size="s" /><span class="fl-w">{t('fl.a.stop')}</span></button>{/if}
  {:else}{@const word = t(f.undone ? 'fl.startOver' : 'fl.start')}<button type="button" class="fl-go" class:primary={!f.undone} data-start aria-label={word} aria-disabled={!!f.block || undefined} title={f.block?.words ?? (wide ? undefined : word)} aria-busy={f.busy === 'start' || undefined} onclick={() => void start()}>{#if f.busy === 'start'}<span class="fl-spin"></span><span class="fl-w">{t('fl.starting')}</span>{:else}<Icon name="play" size="s" /><span class="fl-w">{word}</span>{/if}</button>{/if}
{/snippet}
{#snippet where()}<button type="button" class="ghost fl-place" title={place} onclick={() => (win = 'dir')}><span class="ell">{place}</span></button>{/snippet}

<main class="main flows-main fl-board" class:fl-finger={coarse} data-split={split}>
  <div class="top fl-head">
    <button type="button" class="icon ghost" aria-label={back} title={back} onclick={nav.up}><Icon name="chevronLeft" /></button>
    {@render title()}
    {#if wide}
      <div class="fl-mid" class:fl-hand={row?.start.how === 'manual'}>{@render where()}<div class="fl-when"><FlowWhen {f} beside={pill?.of === 'block' ? pill.words : ''} /></div></div>{@render said()}
      <button type="button" class="icon ghost" data-more aria-haspopup="menu" aria-label={t('sec.more')} title={t('sec.more')} onclick={more}><Icon name="more" /></button>{@render main_()}
      <button type="button" class="fl-runs" data-runs aria-pressed={side === 'runs'} aria-label="{t('fl.runs')} {row?.runs ?? 0}" title={t('fl.runs')} onclick={openRuns}><Icon name="repeat" size="s" /><span class="fl-w">{t('fl.runs')}</span><span class="num">{row?.runs ?? 0}</span></button>
    {:else}
      <span class="sp"></span>
      <div class="seg" role="group" aria-label={t('fl.view')}>{#each ['canvas', 'strip'] as const as v (v)}<button type="button" class:active={flows.choice === v} aria-pressed={flows.choice === v} data-view={v} onclick={() => flows.choose(v)}>{t(`fl.view.${v === 'strip' && flows.laid === 'list' ? 'list' : v}`)}</button>{/each}</div>
      <button type="button" class="icon ghost" data-more aria-haspopup="menu" aria-label={t('sec.more')} onclick={more}><Icon name="more" /></button>{@render main_()}
    {/if}
  </div>
  {#if !wide}<div class="fl-sub">{@render said()}{#if !shown && !f.openRun}{#if pill?.of !== 'block'}{@render where()}{/if}<div class="fl-when"><FlowWhen {f} narrow beside={pill?.of === 'block' ? pill.words : ''} /></div>{/if}</div>{/if}
  {#if f.past}<div class="fl-says" data-past data-tone={run ? toneOf(run) : undefined}>
      <span class="fl-tx">{#if f.runGone}{t('fl.rl.gone')}{:else if run?.state === 'skipped'}{headWords(run, f.ws)}{:else if run}{@const w = runWords(run, f.ws)}<b>{t('fl.run', { n: run.n })}</b> · {moment(run.started_at)} · <span class="fl-tone">{w.word}</span>{w.more ? ` · ${w.more}` : ''}<span class="fl-dim">{` · ${t('fl.past.note')}`}</span>{:else}{f.shown.err || t('common.loading')}{/if}</span>
      {#if f.shown.err && !f.runGone}<button type="button" class="sm" onclick={() => f.again()}>{t('common.retry')}</button>{/if}<button type="button" class="sm" data-to-scheme onclick={toScheme}>{f.openRun ? t('fl.past.toRun', { n: f.openRun.n }) : t('fl.past.back')}</button></div>
  {:else if f.locked === 'odd'}<div class="fl-says fl-warn" role="note"><span class="fl-tx">{t('fl.odd')}</span></div>{/if}
  {#if shown && f.older}<div class="fl-says fl-warn" role="note" data-older><span class="fl-tx">{t('fl.o.rev')}</span></div>{/if}
  {#if f.shown.err && !f.past && (run || f.openRun)}<div class="fl-says fl-warn" role="alert" data-run-old><span class="fl-tx">{t('fl.list.old', { why: f.shown.err })}</span><button type="button" class="sm" onclick={() => f.again()}>{t('common.retry')}</button></div>{/if}
  {#if f.said && !f.said.step}<div class="fl-says fl-bad" role="alert" data-refused><span class="fl-tx">{f.said.words}</span><button type="button" class="icon sm ghost" aria-label={t('common.close')} title={t('common.close')} onclick={() => f.unsay()}><Icon name="x" size="s" /></button></div>{/if}

  <div class="fl-stage" class:fl-low={!wide && side !== ''}>
    {#key f.id}<FlowCanvas bind:this={canvas} {f} {coarse} told={side === 'step' && !f.sel ? sid : ''} adding={!!here.add} onadd={ask} onopen={openStep} onrest={() => { if (!own && side) shut(); }} onleave={() => { if (side) shut(); }} onchat={(chat) => nav.chat(f.ws, chat)} onstart={() => void start()} ontell={(words) => { told = words; }} onring={(key) => { ring = key; }} />{/key}
    {#if side}
      <!-- svelte-ignore a11y_no_noninteractive_element_interactions -->
      <aside class="fl-panel" bind:this={aside} onkeydown={leave} data-panel={side} aria-label={side === 'runs' ? t('fl.runs') : step ? stepName(step) : t('fl.o.pick')}>
        <div class="fl-ph">{#if side === 'runs'}<Icon name="repeat" size="s" /><b>{t('fl.runs')}</b>{:else if step}<Icon name={iconOf(step)} size="s" /><b class="ell" title={stepName(step)}>{stepName(step)}</b>{/if}<span class="sp"></span><button type="button" class="icon ghost" data-close aria-label={t('common.close')} title={t('common.close')} onclick={shut}><Icon name="x" /></button></div>
        <!-- (`data-following`: read from its beginning — Md.svelte takes a box at its end for a chat that follows its last message) -->
        <div class="fl-pb" data-following="false">{#key `${f.id}|${side}|${side === 'runs' ? '' : sid}`}{#if side === 'runs'}<RunList {f} onrun={pickRun} />{:else if !sid}<p class="muted">{t('fl.o.pick')}</p>{:else if side === 'form'}<StepForm {f} id={sid} onclose={shut} />{:else}<StepRun {f} id={sid} bare={coarse} onform={coarse && !f.past && f.graph && stepOf(f.graph, sid) ? toForm : undefined} onanswer={answered} />{/if}{/key}</div>
      </aside>
    {/if}
  </div>
  <p class="fl-vh" aria-live="polite">{told}</p>
</main>
{#if win}<FlowWindows {f} what={win} onclose={() => (win = '')} />{/if}
{#if ring && !f.locked}<RingWindow {f} arrow={ring} onclose={() => (ring = '')} />{/if}

<style>
  .fl-head { container: flhead / inline-size; gap: 8px; } .fl-head > :global(*) { flex: none; } .fl-head > .sp { flex: 1 1 0; min-width: 0; }
  .fl-nm { max-width: clamp(120px, 26cqw, 320px); min-width: 0; padding: 0 6px; font-size: 14px; font-weight: 600; color: var(--fg-1); justify-content: flex-start; } .fl-head > .fl-nm { flex: none; } input.fl-nm { width: clamp(120px, 26cqw, 320px); }
  /* (no pill: the row is empty in the middle, and a name cut beside an empty place is cut for nothing) */
  .fl-nm.fl-free { max-width: 320px; } input.fl-nm.fl-free { width: 320px; }
  /* (below 860 px nothing else stands in the row: it takes what the switch leaves) */
  .fl-board:not([data-split="panel"]) .fl-nm { max-width: none; flex: 0 1 auto; } .fl-board:not([data-split="panel"]) input.fl-nm { flex: 1 1 200px; }
  .fl-head > .fl-back { height: 32px; }
  .fl-place { flex: 0 1 auto; min-width: 0; padding: 0 6px; font-size: 12.5px; line-height: 16px; font-weight: 400; color: var(--fg-3); }
  /* One gives way after the other, not all of them a little — a word cut by a pixel is "…" already: this part has what the rest leaves, the place in it what the
     schedule leaves; the name never, the pill when nothing else can. The place goes whole when nothing of it could be read: then the two do not fit one line, and
     the line it is on is not seen (the lines stand from below, so the schedule's is the upper one). (The words of the schedule never lie over the pill; what the
     finger presses of the switch may stick out of its box) */
  .fl-head > .fl-mid { --mid: 32px; flex: 1 1 0; min-width: 36px; height: var(--mid); display: flex; flex-wrap: wrap-reverse; align-items: center; align-content: flex-end; gap: 16px 8px; overflow: clip; overflow-clip-margin: 6px; }
  /* (its least width is the switch's: a start by hand has none) */ .fl-mid.fl-hand { min-width: 0; }
  .fl-mid > .fl-place { flex: 1 0 88px; max-width: max-content; height: var(--mid); } .fl-when { min-width: 36px; } .fl-mid > .fl-when { flex: 0 1 auto; display: flex; align-items: center; height: var(--mid); overflow: clip; overflow-clip-margin: 6px; }
  .fl-pill { position: relative; display: flex; align-items: center; cursor: pointer; height: 28px; min-width: 72px; max-width: clamp(340px, 50cqw - 270px, 480px); padding: 0 12px; gap: 7px; border-radius: 999px; font-size: 12.5px; font-weight: 500; color: var(--fg-2); background: var(--bg-3); border: 1px solid var(--line-2); } .fl-pill > :global(:is(svg, .dot)) { flex: none; } .fl-pill::after { content: ''; position: absolute; inset: -8px 0; } .fl-head > .fl-pill { flex: 0 1 auto; }
  .fl-pill[data-tone="work"] { background: var(--accent-soft); border-color: color-mix(in srgb, var(--accent) 45%, transparent); color: var(--accent-text); } .fl-pill:is([data-tone="wait"], [data-tone="pause"]) { background: var(--warn-soft); border-color: color-mix(in srgb, var(--warn) 45%, transparent); color: var(--warn-text); }
  .fl-pill[data-tone="fail"] { background: var(--bad-soft); border-color: color-mix(in srgb, var(--bad) 45%, transparent); color: var(--bad-text); } .fl-pill[data-tone="done"] { background: var(--ok-soft); border-color: transparent; color: var(--ok-text); }
  .fl-pill[data-tone="block"] { background: var(--warn-soft); border-color: color-mix(in srgb, var(--warn) 45%, transparent); color: var(--warn-text); }
  /* (the last run tells of itself quietly: its dot has the colour) */
  .fl-pill[data-pill="last"] { background: transparent; border-color: var(--line-2); font-weight: 400; }
  .fl-go { min-width: 118px; } .fl-go.primary[aria-disabled="true"] { background: var(--bg-3); color: var(--fg-3); border-color: var(--line-2); } .fl-go.danger { border-color: color-mix(in srgb, var(--bad) 45%, transparent); }
  .fl-runs .num { color: var(--fg-3); } .fl-runs[aria-pressed="true"] { background: var(--accent-soft); border-color: transparent; color: var(--accent-text); } .fl-runs[aria-pressed="true"] .num { color: inherit; }
  /* (without the place the middle is mostly empty there: the pill is read further instead) */
  @container flhead (max-width: 1099.9px) { .fl-place { display: none; } .fl-runs .fl-w { display: none; } .fl-pill { max-width: 420px; } }
  /* ---- the lines under the head */
  .fl-sub { flex: none; display: flex; align-items: center; justify-content: space-between; gap: 8px; height: 36px; padding: 0 8px; border-bottom: 1px solid var(--line-1); background: var(--bg-1); } .fl-sub .fl-pill { max-width: none; flex: 0 1 auto; } .fl-sub .fl-when { flex: 0 1 auto; }
  .fl-says { flex: none; display: flex; align-items: center; gap: 12px; min-height: 40px; padding: 5px 14px; font-size: 12.5px; line-height: 17px; color: var(--fg-2); background: var(--bg-1); border-bottom: 1px solid var(--line-1); } .fl-says .fl-tx { flex: 1 1 auto; min-width: 0; overflow-wrap: anywhere; } .fl-says button { flex: none; } .fl-says b { font-weight: 600; color: var(--fg-1); } .fl-says .fl-dim { color: var(--fg-3); }
  @media (pointer: coarse) { .fl-says button { position: relative; height: 28px; min-height: 28px !important; } .fl-says button::after { content: ''; position: absolute; inset: -8px 0; } }
  .fl-says.fl-bad { color: var(--bad-text); background: var(--bad-soft); } .fl-says.fl-warn { color: var(--warn-text); background: var(--warn-soft); }
  .fl-says[data-tone="done"] .fl-tone { color: var(--ok-text); } .fl-says[data-tone="fail"] .fl-tone { color: var(--bad-text); } .fl-says[data-tone="work"] .fl-tone { color: var(--accent-text); } .fl-says:is([data-tone="wait"], [data-tone="pause"]) .fl-tone { color: var(--warn-text); }
  /* ---- the canvas and what stands beside it: a panel of 400 px from 860 px, below it the lower half, on a low lying screen the right part */
  .fl-stage { flex: 1 1 0; min-height: 0; min-width: 0; display: flex; } .fl-board[data-split="below"] .fl-stage { flex-direction: column; }
  .fl-panel { flex: none; min-width: 0; min-height: 0; display: flex; flex-direction: column; background: var(--bg-1); } .fl-board[data-split="panel"] .fl-panel { width: 400px; border-left: 1px solid var(--line-1); }
  .fl-board[data-split="below"] .fl-panel { flex: 0 0 max(50%, 260px); border-top: 1px solid var(--line-2); } .fl-board[data-split="beside"] .fl-panel { width: min(340px, 50%); border-left: 1px solid var(--line-2); }
  .fl-ph { flex: none; display: flex; align-items: center; gap: 8px; height: 44px; padding: 0 6px 0 14px; border-bottom: 1px solid var(--line-1); font-size: 13.5px; } .fl-ph b { min-width: 0; font-weight: 600; } .fl-ph > :global(svg) { color: var(--fg-3); }
  .fl-pb { flex: 1 1 0; min-height: 0; overflow: auto; overscroll-behavior: contain; padding: 14px; }
  /* the keyboard of a Fold takes half of the screen: what is typed has the whole height, the canvas comes back as it was */
  :global(html[data-kbd]) .fl-stage.fl-low > :global(.fl-canvas) { display: none; } :global(html[data-kbd]) .fl-stage.fl-low > .fl-panel { flex: 1 1 0; width: auto; }
  /* ("+ Step" stands in the right corner there, "saved" over it: a message of the app with its nine seconds would lie on both) */
  @media (max-width: 859.9px) { :global(:root:not([data-flow-sheet]) .app:has(.fl-stage:not(.fl-low)) ~ .toasts) { bottom: calc(84px + env(safe-area-inset-bottom)); } }
  .fl-vh { position: absolute; width: 1px; height: 1px; margin: -1px; padding: 0; overflow: hidden; clip-path: inset(50%); white-space: nowrap; }
  @media (pointer: coarse) { .fl-head > .fl-mid { --mid: 44px; } .fl-head .fl-nm { font-size: 14px; } .fl-go { min-width: 0; } .fl-board:not([data-split="panel"]) .fl-go .fl-w { display: none; } .fl-board:not([data-split="panel"]) .fl-go { width: 44px; padding: 0; } .fl-sub button { position: relative; height: 28px; min-height: 28px !important; } .fl-sub button::after { content: ''; position: absolute; inset: -8px 0; } }
</style>
