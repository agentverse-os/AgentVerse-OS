<!-- The strip of a phone: any scheme as one line of equal cards that is swiped sideways, a fork as tracks one above another behind a bracket, words where a card
     stands elsewhere (strip.ts tells what stands where). `edit` — the scheme with a "+" in every line and at every open end; `run` — the same with what the run did,
     and no "+". The box scrolls by itself: no gesture is written here. What "Start" does not lead to stands under it, each row in a box of its own. Its cards and
     "+" are not buttons: a real one is centred, 44 px high under a finger, and framed by two of the schemes. -->
<script lang="ts">
  import { onDestroy } from 'svelte';
  import Icon from '../Icon.svelte';
  import { t } from '../i18n';
  import { stepName } from '../flowsLite';
  import { inSight } from '../fold.svelte';
  import { exitsOf, forth, keyOf, type Arrow, type Graph, type Step } from './graph';
  import type { AddAt } from './open.svelte';
  import { backTo, botWords, byWords, cardWords, engineWords, gistOf, plusWords, toWords, walked, type Look } from './say';
  import { strip, type Item, type Track } from './strip';
  import { TINT } from './FlowMini.svelte';
  import StepIcon from './StepIcon.svelte';
  import StepState from './StepState.svelte';
  import { pressed } from './press';
  let { graph, mode, sel, look, fault, onstep, onadd, onhand, ring, onring, ws = '', label = '' }: {
    graph: Graph; mode: 'edit' | 'run'; sel: string | null; look: (id: string) => Look; fault: (id: string) => string; onstep: (id: string) => void; onadd?: (at: AddAt) => void;
    /** moved by the owner, not by `show` */ onhand?: () => void;
    /** what an arrow back says — "up to 5 rounds", "round 2 of 5" — and where its circle stands (say.ts `ringTone`); it was pressed */ ring?: (a: Arrow) => { words: string; tone: '' | 'work' | 'wait' | 'done' }; onring?: (key: string) => void;
    /** the workspace: its catalogue names the models */ ws?: string; label?: string;
  } = $props();

  const edit = $derived(mode === 'edit');
  const drawn = $derived(strip(graph));
  const steps = $derived(new Map(graph.steps.map((s) => [s.id, s])));
  /** a step nothing leaves, though it could: a "+" stands behind it */
  const ends = $derived(new Set(graph.steps.filter((s) => exitsOf(s.kind).length === 1 && !forth(graph).arrows.some((a) => a.from === s.id)).map((s) => s.id)));
  const itemKey = (i: Item): string => (i.t === 'step' ? `s|${i.id}` : i.t === 'fork' ? `f|${i.of}` : i.t === 'on' ? `o|${i.id}` : i.t === 'after' ? 'a' : i.t === 'back' ? `b|${keyOf(i.a)}` : `e|${i.exit}`);
  /** a track is its arrow: a step put in moves no card out of its row */
  const trackKey = (of: string, tr: Track): string => { const i = tr.row[0]; return i && 'in' in i && i.in[0] ? keyOf(i.in[0]) : `${of}|${tr.exit}`; };
  /** the second line of a card in the editor: what works, who decides, where it goes */
  const lineOf = (s: Step): string => (s.kind === 'agent' ? engineWords(s, ws) : s.kind === 'bot' ? botWords(s, ws).words : s.kind === 'start' ? gistOf(s, ws).line : s.kind === 'condition' ? byWords(s) : s.kind === 'send' ? toWords(s).words : '');

  // ---- what a run did to a line: solid — it was gone along; bright — towards the step the run stands at, marching while that one works; else pale dashes
  const taken = (a: Arrow): boolean => { const l = look(a.from); return l.tone === 'done' && (a.exit === '' || l.exit === a.exit); };
  function wireOf(arrows: Arrow[]): '' | 'work' | 'wait' | 'done' {
    if (!edit && arrows.some((a) => walked(look(a.from), look(a.to), a.exit))) return 'done'; const a = edit ? null : arrows.find(taken); if (!a) return ''; const to = look(a.to).tone; return to === 'work' || to === 'wait' || to === 'done' ? to : '';
  }
  /** the way a condition did not take */
  const passedBy = (of: string, tr: Track): boolean => { const x = edit || !tr.exit ? '' : look(of).exit; return !!x && x !== tr.exit; };

  // ---- its place
  let host = $state<HTMLElement | null>(null);
  /** the owner's hand was on it since the last `show` */
  let hand = false;
  function held(box: HTMLElement) {
    const on = () => { hand = true; }, moved = () => { if (hand) onhand?.(); };
    for (const e of ['touchstart', 'wheel', 'pointerdown', 'keydown']) box.addEventListener(e, on, { passive: true }); box.addEventListener('scroll', moved, { passive: true });
  }
  const calm = () => typeof matchMedia === 'function' && matchMedia('(prefers-reduced-motion: reduce)').matches;
  /** the card it was shown at last */
  let shown = '';
  /** The card comes to the middle; `onhand` is not called for it. `how`: `auto` — at once, without motion. `page` — the page is moved too, where the strip is out of sight on it. */
  export function show(id: string, how: 'smooth' | 'auto' = 'smooth', page = true): void { const box = middle(id, how); if (box) { hand = false; shown = id; if (page) inSight(box); } }
  function middle(id: string, how: 'smooth' | 'auto'): HTMLElement | null {
    const el = host?.querySelector<HTMLElement>(`[data-step="${CSS.escape(id)}"]`), box = el?.closest<HTMLElement>('[data-flow-strip]'); if (!el || !box || !box.clientWidth) return null;
    const r = el.getBoundingClientRect(), b = box.getBoundingClientRect(), behavior = calm() ? 'auto' : how;
    box.scrollTo({ left: box.scrollLeft + r.left - b.left - (box.clientWidth - r.width) / 2, top: box.scrollTop + r.top - b.top - (box.clientHeight - r.height) / 2, behavior }); return box;
  }
  /** The window has changed — turned, folded, beside another app —: the card shown last is in the middle of the new one too, unless the owner has moved the strip since. (The strip alone: the
   *  page under a finger stays, a browser changes its window by its own bars while it is scrolled) */
  const again = () => requestAnimationFrame(() => { if (shown && !hand) middle(shown, 'auto'); });
  /** the card a press on "next — …" has found: its frame for a second */
  let lit = $state(''); let litT: ReturnType<typeof setTimeout> | undefined;
  export function find(id: string): void { show(id); lit = id; clearTimeout(litT); litT = setTimeout(() => { lit = ''; }, 1000); }
  onDestroy(() => clearTimeout(litT));
</script>

<svelte:window onresize={again} />

{#snippet plus(at: AddAt)}
  {@const words = plusWords(graph, at)}
  <div class="fl-plus" role="button" tabindex="0" data-plus aria-label={words} title={words} onclick={() => onadd?.(at)} onkeydown={pressed(() => onadd?.(at))}><i><Icon name="plus" size="s" /></i></div>
{/snippet}

<!-- the line into an item: a "+" stands in it while the scheme is edited -->
{#snippet link(arrows: Arrow[])}
  {#if edit && onadd}<i class="fl-w"></i>{@render plus({ arrows })}<i class="fl-w"></i>
  {:else}{@const w = wireOf(arrows)}<i class="fl-w {edit ? '' : 'run'} {w}" data-line={w || 'rest'}></i>{/if}
{/snippet}

<!-- "↺ back to 'Run the tests' · round 2 of 5" -->
{#snippet turned(a: Arrow)}<i aria-hidden="true">↺</i><span>{backTo(graph, a)}</span><b>{ring?.(a).words ?? ''}</b>{/snippet}

{#snippet card(s: Step)}
  {@const k = look(s.id)}
  {@const g = gistOf(s, ws)}
  {@const line = edit ? lineOf(s) : ''}
  {@const bad = edit ? fault(s.id) : ''}
  <div class="fl-box" class:pick={sel === s.id} class:lit={lit === s.id}><div class="card-s fl-sc" role="button" tabindex="0" data-step={s.id} data-kind={s.kind} data-tone={edit ? 'rest' : k.tone} data-fault={bad ? '' : undefined} aria-pressed={edit ? undefined : sel === s.id}
    aria-label={cardWords(graph, s, edit ? { ...k, line: '', foot: bad } : k)} style:--k="var({TINT[s.kind] ?? '--fg-3'})" onclick={() => onstep(s.id)} onkeydown={pressed(() => onstep(s.id))}>
    <span class="fl-sq" class:fl-face={s.kind === 'bot'}><StepIcon {s} {ws} px={28} /></span>
    <span class="fl-in">
      <b class="fl-n">{stepName(s)}</b>
      {#if line}<span class="fl-l">{line}</span>{/if}
      {#if g.text}<span class="fl-x">{g.text}</span>{/if}
      {#if bad}<span class="fl-bad">{bad}</span>{/if}
      {#if !edit}<span class="fl-s"><StepState look={k} /></span>{/if}
    </span>
  </div></div>
{/snippet}

{#snippet row(items: Item[])}
  {#each items as i, n (itemKey(i))}
    <div class="fl-it" role="listitem">
      {#if i.t === 'fork'}<i class="fl-w"></i>{@render fork(i.of, i.tracks, !!i.meet)}
      {:else}
        {#if i.t === 'end'}{#if edit && onadd}<i class="fl-w"></i>{@render plus({ from: i.from, exit: i.exit })}{:else}<i class="fl-w run"></i>{/if}
        {:else if i.t === 'back' && !edit}{@const w = ring?.(i.a).tone ?? ''}<i class="fl-w run {w}" data-line={w || 'rest'}></i>
        {:else if i.in.length}{@render link(i.in)}{/if}
        {#if i.t === 'step'}{@render card(steps.get(i.id)!)}
          {#if n === items.length - 1 && edit && onadd && ends.has(i.id)}<i class="fl-w"></i>{@render plus({ from: i.id, exit: '' })}{/if}
        {:else if i.t === 'back'}{@const a = i.a}{@const go = onring && (edit || !!look(a.from).line)}{@const tone = edit ? '' : ring?.(a).tone ?? ''}
          <!-- (what stands behind it comes after the circle: a "+" there puts a step out of it) -->
          {#if go}<div class="fl-back go" data-back={keyOf(a)} data-went={tone || undefined} role="button" tabindex="0" onclick={() => onring?.(keyOf(a))} onkeydown={pressed(() => onring?.(keyOf(a)))}>{@render turned(a)}</div>
          {:else}<div class="fl-back" data-back={keyOf(a)} data-went={tone || undefined}>{@render turned(a)}</div>{/if}
          {#if n === items.length - 1 && edit && onadd && ends.has(a.from)}<i class="fl-w"></i>{@render plus({ from: a.from, exit: '' })}{/if}
        {:else if i.t === 'on'}{@const to = i.id}<div class="fl-say go" role="button" tabindex="0" data-say="on" data-on={to} onclick={() => find(to)} onkeydown={pressed(() => find(to))}><Icon name="cornerUp" size="s" /><span>{t('fl.sp.on', { step: stepName(steps.get(to)!) })}</span></div>
        {:else}<span class="fl-say" data-say={i.t}>{t(i.t === 'after' ? 'fl.sp.after' : 'fl.sp.end')}</span>{/if}
      {/if}
    </div>
  {/each}
{/snippet}

{#snippet fork(of: string, tracks: Track[], closes: boolean)}
  {@const joined = tracks.map((x) => x.joins)}
  <div class="fl-fork" class:closes>
    {#each tracks as x, n (trackKey(of, x))}
      <!-- (the closing bracket runs from the first way that comes to it to the last one; a way between them that does not is passed by) -->
      <div class="fl-track" class:passed={passedBy(of, x)} class:joins={joined[n]} class:from={joined.includes(true) && joined.indexOf(true) < n} class:on={joined.lastIndexOf(true) > n} role="group" aria-label={x.exit ? t(x.exit === 'yes' ? 'fl.add.yes' : 'fl.add.no') : undefined} data-exit={x.exit || undefined}>
        {#if x.exit}<b class="fl-way {x.exit}" aria-hidden="true">{t(x.exit === 'yes' ? 'fl.sp.yes' : 'fl.sp.no')}</b>{/if}
        <div class="fl-seq" role="list">{@render row(x.row)}</div>
        {#if x.out.length && edit && onadd}<i class="fl-w"></i>{@render plus({ arrows: x.out })}{/if}
        {#if joined[n]}<i class="fl-w fill {edit ? '' : 'run'} {x.out.length ? wireOf(x.out) : ''}"></i>{/if}
      </div>
    {/each}
  </div>
{/snippet}

<div class="fl-strips" class:edit bind:this={host}>
  {#if drawn.row.length}<div class="fl-strip" data-flow-strip={mode} role="list" aria-label={label || undefined} use:held>{@render row(drawn.row)}</div>{/if}
  {#if drawn.loose.length}
    <div class="h-sec fl-loose">{t('fl.sp.loose')}</div>
    {#each drawn.loose as r (r[0].t === 'step' ? r[0].id : '')}<div class="fl-strip" data-flow-strip="loose" role="list" use:held>{@render row(r)}</div>{/each}
  {/if}
</div>

<style>
  /* (mixed with the ground, not transparent: where two lines meet nothing shines through) */
  .fl-strips { --wire: var(--fg-3); flex: none; min-width: 0; }
  .fl-strip { flex: none; display: flex; align-items: center; padding: 12px 16px; overflow: auto hidden; overscroll-behavior-x: contain; scrollbar-width: none; }
  .fl-strip::-webkit-scrollbar { display: none; }
  /* (the last card keeps the room of the end: a flex box that scrolls drops its right padding in some browsers) */
  .fl-strip::after { content: ''; flex: none; width: 1px; height: 1px; margin-left: -1px; }
  /* a mouse has no other way to move it than its bar */
  @media (hover: hover) and (pointer: fine) { .fl-strip { scrollbar-width: thin; } .fl-strip::-webkit-scrollbar { display: block; } }
  /* a tall scheme does not push what the run says out of sight: the strip scrolls up and down in itself */
  .fl-strips:not(.edit) .fl-strip { max-height: calc(var(--app-h, 100dvh) * .5); overflow-y: auto; align-items: safe center; }
  .fl-loose { margin: 8px 16px 0; }
  .fl-seq { flex: none; display: flex; align-items: center; }
  .fl-it { flex: none; display: flex; align-items: center; }

  /* ---- lines */
  .fl-w { flex: none; width: 16px; height: 2px; background: var(--wire); }
  .fl-w.run { --wire-now: var(--wire); width: 28px; background: linear-gradient(90deg, var(--wire-now) 50%, transparent 50%) 0 0 / 10px 100% repeat-x; }
  .fl-w.run.done { background: var(--fg-2); }
  .fl-w.run:is(.work, .wait) { --wire-now: var(--accent); }
  .fl-w.run.work { animation: fl-go 1.2s steps(12) infinite; }
  @keyframes fl-go { to { background-position-x: 10px; } }
  .fl-w.fill, .fl-w.run.fill { flex: 1 0 12px; width: auto; }
  /* (44 px to the finger, 28 to the eye: it lies over the ends of its two lines) */
  .fl-plus { position: relative; z-index: 1; flex: none; display: grid; place-items: center; width: 44px; height: 44px; margin: -8px; border-radius: 50%; cursor: pointer; }
  .fl-plus > i { display: grid; place-items: center; width: 28px; height: 28px; border: 1px solid var(--line-2); border-radius: 50%; background: var(--bg-1); color: var(--fg-3); transition: color var(--dur), border-color var(--dur); }
  .fl-plus:active > i { background: var(--accent-soft); color: var(--accent); border-color: var(--accent); }
  @media (hover: hover) { .fl-plus:hover > i { color: var(--accent); border-color: var(--accent); } }
  .fl-plus:focus-visible { outline: 2px solid var(--accent); outline-offset: -7px; border-radius: 50%; }

  /* ---- a fork: each track brings its piece of the bracket — the line down its left edge, from the middle of the first to the middle of the last, and the one to its row */
  .fl-fork { flex: none; display: flex; flex-direction: column; }
  .fl-track { position: relative; display: flex; align-items: center; padding: 8px 0 8px 16px; transition: opacity .15s; }
  .fl-track::before { content: ''; position: absolute; left: 0; top: 0; bottom: 0; width: 16px; pointer-events: none;
    background: linear-gradient(var(--wire), var(--wire)) 0 0 / 2px 100% no-repeat, linear-gradient(var(--wire), var(--wire)) 0 50% / 100% 2px no-repeat; }
  .fl-track:first-child::before { top: calc(50% - 1px); background-position: 0 0, 0 0; }
  .fl-track:last-child::before { bottom: calc(50% - 1px); background-position: 0 0, 0 100%; }
  .closes > .fl-track { padding-right: 16px; }
  .fl-track::after { content: none; position: absolute; right: 0; top: 0; bottom: 0; width: 16px; pointer-events: none; }
  /* …and at the right, where the ways meet: `joins` — this one comes to it; `from`, `on` — the line comes from above, goes on below */
  .fl-track.joins::after { content: ''; background: linear-gradient(var(--wire), var(--wire)) 100% 0 / 2px 100% no-repeat, linear-gradient(var(--wire), var(--wire)) 0 50% / 100% 2px no-repeat; }
  .fl-track.joins:not(.from)::after { top: calc(50% - 1px); background-position: 100% 0, 0 0; }
  .fl-track.joins:not(.on)::after { bottom: calc(50% - 1px); background-position: 100% 0, 0 100%; }
  .fl-track.from.on:not(.joins)::after { content: ''; background: linear-gradient(var(--wire), var(--wire)) 100% 0 / 2px 100% no-repeat; }
  .fl-way { flex: none; width: 40px; text-align: center; font-size: 13px; font-weight: 600; } .fl-way.yes { color: var(--ok-text); } .fl-way.no { color: var(--bad-text); }
  .fl-track.passed { opacity: .55; }

  /* ---- a card */
  .fl-box { position: relative; flex: none; }
  .fl-sc { width: 236px; padding: 9px 11px; display: grid; grid-template-columns: 30px minmax(0, 1fr); gap: 0 10px; align-items: center; text-align: left; cursor: pointer; user-select: none; -webkit-user-select: none; -webkit-touch-callout: none; }
  .fl-sc:active { background: var(--bg-3); }
  @media (hover: hover) { .fl-sc:hover { border-color: var(--line-3); } }
  .fl-sq { width: 30px; height: 30px; border-radius: 8px; display: grid; place-items: center; color: var(--fg-1); background: color-mix(in srgb, var(--k) 24%, transparent); }
  .fl-sq.fl-face { background: none; }
  .fl-in { min-width: 0; display: grid; grid-template-columns: minmax(0, 1fr); }
  .fl-n, .fl-l { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; font-size: 12.5px; line-height: 18px; }
  .fl-n { font-weight: 600; color: var(--fg-1); } .fl-l { color: var(--fg-3); }
  .fl-x { font-size: 13px; line-height: 18px; color: var(--fg-2); overflow: hidden; overflow-wrap: anywhere; display: -webkit-box; -webkit-box-orient: vertical; -webkit-line-clamp: 3; line-clamp: 3; }
  .fl-bad { margin-top: 2px; font-size: 12px; line-height: 16px; color: var(--warn-text); overflow: hidden; overflow-wrap: anywhere; display: -webkit-box; -webkit-box-orient: vertical; -webkit-line-clamp: 2; line-clamp: 2; }
  /* (always there: no card grows while a run goes on) */
  .fl-s { height: 17px; margin-top: 2px; }
  /* the ring of a state; what was not done is pale inside its frame */
  .fl-sc:is([data-tone="work"], [data-tone="wait"], [data-tone="fail"]) { outline: 2px solid var(--ring); outline-offset: 1px; } .fl-sc[data-tone="wait"] { --ring: var(--warn); } .fl-sc[data-tone="fail"] { --ring: var(--bad); }
  .fl-sc[data-tone="work"] { --ring: var(--accent); animation: fl-breathe 1.4s ease-in-out infinite; }
  @keyframes fl-breathe { 50% { outline-color: color-mix(in srgb, var(--accent) 40%, transparent); } }
  .fl-sc:is([data-tone="skip"], [data-tone="stop"], [data-tone="far"]) > * { opacity: .55; } .fl-track.passed .fl-sc > * { opacity: 1; }
  /* the chosen one: a thin frame of its own around the ring (not a shadow: "Retro" makes its bevel of it) */
  .fl-box:is(.pick, .lit)::after { content: ''; position: absolute; inset: -6px; border: 1.5px solid color-mix(in srgb, var(--accent) 75%, transparent); border-radius: calc(var(--r-3) + 5px); pointer-events: none; }
  .fl-sc:focus-visible { outline: 2px solid var(--accent); outline-offset: 2px; }

  /* ---- an arrow back: what it leads to, and how many times */
  .fl-back { flex: none; position: relative; display: grid; grid-template-columns: auto minmax(0, 1fr); align-items: center; gap: 0 8px; max-width: 210px; min-height: 44px; padding: 6px 12px 6px 10px; border: 1px dashed var(--line-3); border-radius: var(--r-3); font-size: 12.5px; line-height: 17px; color: var(--fg-2); overflow-wrap: anywhere; } .fl-back > i { grid-row: 1 / 3; font-style: normal; font-size: 17px; color: var(--fg-3); } .fl-back > b { font-weight: 600; font-variant-numeric: tabular-nums; }
  .fl-back.go { cursor: pointer; user-select: none; -webkit-user-select: none; } .fl-back.go:active { background: var(--bg-3); } @media (hover: hover) { .fl-back.go:hover { border-color: var(--accent); } } .fl-back:focus-visible { outline: 2px solid var(--accent); outline-offset: 2px; }
  .fl-back[data-went="work"] { border: 1px solid var(--accent); } .fl-back[data-went="work"] > :is(i, b) { color: var(--accent-text); } .fl-back[data-went="wait"] { border: 1px solid var(--warn); } .fl-back[data-went="wait"] > :is(i, b) { color: var(--warn-text); }
  /* ---- words in the place of a card */
  .fl-say { display: block; max-width: 236px; padding: 0 8px; font-size: 12.5px; line-height: 17px; color: var(--fg-3); overflow-wrap: anywhere; }
  .fl-say.go { position: relative; display: flex; align-items: center; gap: 6px; cursor: pointer; text-decoration: underline dotted; text-underline-offset: 3px; } .fl-say.go > :global(svg) { flex: none; }
  .fl-say.go::after { content: ''; position: absolute; inset: -14px 0; }
  @media (hover: hover) { .fl-say.go:hover { color: var(--fg-1); } }
  @media (prefers-reduced-motion: reduce) { .fl-w.run.work, .fl-sc[data-tone="work"] { animation: none; } .fl-track { transition: none; } }
</style>
