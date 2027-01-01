<!-- The scheme as a list of steps, from top to bottom: the second look of the strip — the same tree (list.ts reads strip.ts), the same words, the same places for a
     new step, no arrows. A way of a fork stands under its word, moved in, with a line at its left; the "+" of a place is at the right edge of the row before it.
     `run` — what a run did: the state of each step on a line of its own, and what a step did opens under its row, one at a time (StepRun.svelte: nothing of an
     answer is written here); a way that was not taken is one line till it is pressed. The rules of a run are those of the page of the strip (FlowRunPage.svelte):
     the step that waits, else one that fell, else the one at work — once it is over, the last answer — is open by itself and in sight, until the owner's hand is on
     the list; what wants him after that is brought to him all the same, unless he has opened a row himself. The box that scrolls is the page's. -->
<script lang="ts">
  import { onDestroy, tick, untrack } from 'svelte';
  import Icon from '../Icon.svelte';
  import { t } from '../i18n';
  import { holdPresses, oneLine, stepName, undecided } from '../flowsLite';
  import { keyOf, stepOf, type Arrow, type Graph, type Step } from './graph';
  import { listOf, within, type Line, type Put, type Way } from './list';
  import type { AddAt, OpenFlow } from './open.svelte';
  import { afterWords, askOf, backTo, botWords, byWords, cardWords, engineWords, gistOf, plusWords, ringTone, ringWords, speaks, tellWords, thenWords, toWords, wayWords, type Look } from './say';
  import { TINT } from './FlowMini.svelte';
  import { pressed } from './press';
  import StepIcon from './StepIcon.svelte';
  import StepRun from './StepRun.svelte';
  import StepState from './StepState.svelte';
  let { f, graph, mode, sel = null, told = '', picked = '', label = '', onstep, onadd, onhand, onshut, onform, onanswer, onring }: {
    f: OpenFlow; graph: Graph; mode: 'edit' | 'run'; /** the row that is marked: its settings are open beside the list. It opens by nothing of that */ sel?: string | null; label?: string;
    /** the step the run tells of by itself; the one the owner has opened */ told?: string; picked?: string;
    onstep: (id: string) => void; onadd?: (at: AddAt) => void; /** moved by the owner, not by `show`, or he reads something in it */ onhand?: () => void; /** he has shut what was open */ onshut?: () => void; /** to the settings of a step */ onform?: (id: string) => void; onanswer?: () => void; /** an arrow back was pressed */ onring?: (key: string) => void;
  } = $props();

  const edit = $derived(mode === 'edit'), drawn = $derived(listOf(graph)), steps = $derived(new Map(graph.steps.map((s) => [s.id, s])));
  const keyOfLine = (l: Line): string => (l.t === 'step' ? `s|${l.id}` : l.t === 'ways' ? `w|${l.of}|${Math.min(l.ways[0].n, 1)}` : l.t === 'then' ? `t|${l.of}` : l.t === 'on' ? `o|${l.id}` : l.t === 'back' ? `b|${keyOf(l.a)}` : l.t);
  /** ways are moved in three times at most, by so many pixels: on a narrow phone the words need the room */
  const DEEP = 3, IN = 20;
  /** Whose a way is, where its step does not stand right over it: "no · All passed?", "way 2 of 2 after 'Build the report'". One that is moved in no further says it
  always. */
  const whoseOf = (of: string, w: Way, deep: number): string => { const s = steps.get(of); return !s || (w.n < 2 && deep < DEEP) ? '' : w.exit ? `· ${askOf(s)}` : afterWords([stepName(s)]); };
  /** what works, who decides, where it goes: before the words of the step in the editor */
  const lineOf = (s: Step): string => (s.kind === 'agent' ? engineWords(s, f.ws) : s.kind === 'bot' ? botWords(s, f.ws).words : s.kind === 'start' ? gistOf(s, f.ws).line : s.kind === 'condition' ? byWords(s) : s.kind === 'send' ? toWords(s).words : '');
  /** "Start" leads to none of these: the first of them is what is to be connected, and says so for all that stands behind it */
  const heads = $derived(new Set(drawn.loose.flatMap((r) => (r[0].t === 'step' ? [r[0].id] : []))));

  // ---- a run
  const run = $derived(edit ? null : f.run), n = $derived(run?.n ?? 0), own = $derived(run ? told : '');
  /** nothing was done at this step, and nothing will be */
  const idle = (id: string): boolean => !edit && ['skip', 'stop', 'far'].includes(f.look(id).tone);
  /** Nothing can be read under such a row: of "Start" its line says all; a message that did not go has no words of its own. */
  const mute = (s: Step): boolean => s.kind === 'start' || (idle(s.id) && !['ask', 'condition'].includes(s.kind) && !oneLine(s.kind === 'send' ? s.text : s.task));
  /** The state of a step in its row: open, it is told whole — "money limit · waits for you since 03:24", "ready · 10 min · ≈ $0,12" —; of "Start" always: who began
  the run and when; so is what a condition said. */
  function saysOf(s: Step, k: Look, whole: boolean): Look {
    // (what stands there of a round before says what came of it then: "round 1 · ready · 10 min · ≈
    // $0.12")
    if (edit || !(whole || k.was !== undefined || (k.tone === 'done' && (s.kind === 'start' || s.kind === 'condition')))) return k;
    const rs = f.stepRun(s.id), short = rs && k.tone === 'wait' && (rs.why === 'money' || undecided(rs, s.kind)) ? k.line : ''; return { ...k, exit: '', line: [short, tellWords(f, s.id)].filter(Boolean).join(' · ') };
  }
  /** Its words: what it is to do; once it has done it, how its answer begins, on as many lines as the task had (`was`): no row grows by an answer. Open, both stand under the row whole. */
  function textOf(s: Step, k: Look, whole: boolean): { text: string; was: string } {
    const task = whole || (!edit && s.kind === 'start') ? '' : gistOf(s, f.ws).text, answer = !edit && !whole && (speaks(s.kind) || s.kind === 'send') && k.tone === 'done' && k.foots === 'said' ? k.foot : ''; return answer ? { text: answer, was: task } : { text: task, was: '' };
  }
  /** how high the task of a step is, now that its answer stands in its place */
  const tall = $state<Record<string, number>>({}), LINE = 18;
  /** the way a condition did not take */
  const passedBy = (of: string, w: Way): boolean => { const x = edit || !w.exit ? '' : f.look(of).exit; return !!x && x !== w.exit; };
  /** …as one line: so many steps were left out in it. 0 — it is written out: no step stands in it, or one another way came to as well */
  const missed = (of: string, w: Way): number => { if (!passedBy(of, w)) return 0; const l = within(w.lines); return l.every((id) => f.look(id).tone === 'skip') ? l.length : 0; };
  /** the ways that were unfolded, each with the number of its run */
  let unfolded = $state.raw<ReadonlySet<string>>(new Set());
  const folded = (w: Way): boolean => !unfolded.has(`${n}|${w.key}`) && !within(w.lines).includes(open);
  /** Whether the words at this place of a row — not a step's — tell of what was not done: they come after a step nobody came to, or stand in such a way (`out`). */
  const paleAt = (l: readonly Line[], i: number, out: boolean): boolean => { for (let k = i - 1; k >= 0; k--) { const x = l[k]; if (x.t === 'step') return idle(x.id); if (x.t === 'ways' || x.t === 'then') return idle(x.of); } return out; };
  /** what stays open since the owner's hand came to the list, whatever the run does: '' — nothing, he has shut it; null — no hand was on it, what is open goes with the run */
  let still = $state<string | null>(null);
  const open = $derived.by((): string => { const a = picked, b = still, c = own, on = !!run, id = a || (b ?? c), s = steps.get(id); return on && s && !mute(s) ? id : ''; });
  /** which row is open, for the page around the list; '' — none */
  export function opened(): string { return open; }
  /** the step that is told of wants the owner: a question, a fall */
  const wants = $derived.by((): string => { const id = own, of = n, s = id ? f.stepRun(id) : null; return s && ['waiting', 'failed', 'stopped'].includes(s.state) ? `${of}|${id}|${s.state}|${s.since}` : ''; });

  let host = $state<HTMLElement | null>(null);
  const box = (): HTMLElement | null => host?.closest<HTMLElement>('.fl-body') ?? null;
  const rowOf = (id: string): HTMLElement | null => host?.querySelector<HTMLElement>(`[data-step="${CSS.escape(id)}"]`) ?? null, oneOf = (id: string): HTMLElement | null => rowOf(id)?.closest<HTMLElement>('.fl-one') ?? null;
  /** The run that was brought into sight last; the row that is not to be moved to the middle: one the owner has pressed stands under his finger and is moved no further than it must be (`near`), one whose
   *  settings he has gone to begins at the upper edge (`top`), for half of the box is theirs. */
  let begun = 0, held: { id: string; to: 'near' | 'top' } | null = null, how: 'smooth' | 'auto' = 'auto';
  /** the owner's hand was on the page since the last `bring` */
  let hand = false;
  const calm = () => typeof matchMedia === 'function' && matchMedia('(prefers-reduced-motion: reduce)').matches, GAP = 8;
  /** The row, with what is open under it, comes into sight: to the middle where it has room, else it begins at the top. */
  function bring(id: string, how: 'smooth' | 'auto', to: 'middle' | 'near' | 'top' = 'middle') {
    const b = box(), e = oneOf(id); if (!b || !e || !b.clientHeight) return; const r = e.getBoundingClientRect(), top = r.top - b.getBoundingClientRect().top, free = b.clientHeight - r.height, over = GAP - free + top;
    const by = to === 'near' ? (top < GAP ? top - GAP : over > 0 ? Math.min(over, top - GAP) : 0) : top - (to === 'middle' && free > 2 * GAP ? free / 2 : GAP); hand = false; if (Math.abs(by) >= 1) b.scrollTo({ top: b.scrollTop + by, behavior: calm() ? 'auto' : how });
  }
  /** (a row in a way that is one line now has no place: the way is unfolded for it) */
  function reveal(id: string) {
    const l: string[] = [], walk = (x: readonly Line[]): boolean => x.some((y) => (y.t === 'step' ? y.id === id : y.t === 'ways' && y.ways.some((w) => walk(w.lines) && !!l.push(`${n}|${w.key}`)))); [drawn.lines, ...drawn.loose].forEach(walk);
    if (l.some((k) => !unfolded.has(k))) unfolded = new Set([...unfolded, ...l]);
  }
  export function show(id: string, how: 'smooth' | 'auto' = 'smooth'): void { bring(id, how); }
  /** so much of a row is seen: 1 — all of it */
  export function seen(id: string): number { const b = box()?.getBoundingClientRect(), r = oneOf(id)?.getBoundingClientRect(); return r && b && r.height ? Math.max(0, Math.min(r.bottom, b.bottom) - Math.max(r.top, b.top)) / r.height : 0; }
  /** The row a press on "next — …" has found, the one the bar of a run leads to, the one whose settings were left: it has a frame for a second. */
  let lit = $state(''), litT: ReturnType<typeof setTimeout> | undefined;
  export function mark(id: string): void { lit = id; clearTimeout(litT); litT = setTimeout(() => { lit = ''; }, 1000); }
  export function find(id: string): void { held = null; reveal(id); mark(id); void tick().then(() => show(id)); }
  onDestroy(() => clearTimeout(litT));

  // with the run again: the bar was pressed, an answer went through; and with another one from its beginning, whatever was pressed in the one before
  let last = 0; $effect(() => { const go = f.follow, of = n; untrack(() => { if (go || of !== last) still = null; if (of !== last) { hand = false; held = null; } last = of; }); });
  // what wants the owner after that is brought to him, wherever he has scrolled — unless he has opened a row himself: then the page tells of it over the list, and nothing opens when he shuts his
  let sought = '', first = true, pull = $state(0);
  $effect(() => { const as = wants; untrack(() => { if (as && as !== sought && !first && !picked) { still = null; held = null; f.follow = true; pull++; } if (as) sought = as; first = false; }); });
  // The open one is in sight — when it opens, and as it grows: what it says comes a moment after its state —, till a hand is on the list. The first one of a run at once, for the next ones the page moves.
  // What has opened so stands where the finger was going: where it can be answered it takes no press for a moment (flowsLite.ts `holdPresses`).
  $effect(() => { const id = open, of = n; void pull; if (id) untrack(() => { if (held?.id === id) return; held = null; how = begun === of ? 'smooth' : 'auto'; begun = of; if (f.stepRun(id)?.can.length) holdPresses(true); bring(id, how); }); });
  $effect(() => {
    // (what it was brought at is measured now: it may have grown before the observer looks for the first time. A line that has come over the list makes the box lower at its top: a row the owner has pressed, and
    // reads, stands where it stood — steady.ts)
    const id = open, b = box(), e = id ? oneOf(id) : null; if (!e || !b) return; const high = () => e.offsetHeight + b.clientHeight, edge = () => b.getBoundingClientRect().top; let was = high(), from = edge();
    const ro = new ResizeObserver(() => { const now = high(), top = edge(), other = now !== was, over = top !== from, to = held?.id === id ? held.to : 'middle'; was = now; from = top; if (other && !hand && !(over && to === 'near')) bring(id, how, to); }); ro.observe(e); ro.observe(b); return () => ro.disconnect();
  });
  /** The owner's hand is on the list — he has scrolled it, unfolded a text —: what is open stays, and the steps at work shut and move nothing any more. (Till the run is read there is nothing to be kept: `own`) */
  function mine() { if (still === null && !picked && own) still = open; onhand?.(); }
  $effect(() => {
    const b = box(); if (!b || edit) return;
    const on = () => { hand = true; }, moved = () => { if (hand) mine(); }, l = ['touchstart', 'touchmove', 'wheel', 'pointerdown', 'keydown'];
    for (const e of l) b.addEventListener(e, on, { passive: true }); b.addEventListener('scroll', moved, { passive: true }); return () => { for (const e of l) b.removeEventListener(e, on); b.removeEventListener('scroll', moved); };
  });
  /** A row that is pressed stands where it stood, although another one above it has shut; what opens under it comes into sight as far as it can. */
  async function press(id: string) {
    if (edit) return onstep(id); const e = rowOf(id), y = e?.getBoundingClientRect().top ?? 0, shuts = open === id; reveal(id); still = ''; held = shuts ? null : { id, to: 'near' }; if (shuts) onshut?.(); else onstep(id);
    await tick(); const b = box(); if (!b || !e?.isConnected) return; b.scrollTop += e.getBoundingClientRect().top - y; if (!shuts) bring(id, 'smooth', 'near');
  }
  /** what makes a row a button to the finger, to the keys and to a reader; one nothing stands under is none */
  const button = (s: Step, k: Look, shown: boolean) => ({ role: 'button', tabindex: 0, 'aria-expanded': edit ? undefined : shown, 'aria-label': cardWords(graph, s, k), onclick: () => void press(s.id), onkeydown: pressed(() => void press(s.id)) });
  /** a way that was not taken, unfolded and folded again; with it goes what is open in it */
  function fold(w: Way) {
    const shut = folded(w), k = `${n}|${w.key}`, inside = within(w.lines).includes(open); unfolded = new Set(shut ? [...unfolded, k] : [...unfolded].filter((x) => x !== k)); if (!shut && inside) { still = ''; onshut?.(); } else mine();
  }
  /** The answer went through: the list goes on with the run — the press on the button was no hand on it, and the same step may be the one that is told of —, and the keyboard with it. */
  function answered() { onanswer?.(); void tick().then(() => { held = null; pull++; if (own && (!document.activeElement || document.activeElement === document.body)) rowOf(own)?.focus({ preventScroll: true }); }); }
  /** To the settings of a step: what is read here stays open, and where they stand beside the list its first line comes to the upper edge — the reason and the text over the buttons are read there. (A run of
   *  before is only looked at, and a step that was deleted since has none) */
  const toForm = (id: string) => (f.past || !f.graph || !stepOf(f.graph, id) ? undefined : () => { still = id; held = { id, to: 'top' }; onhand?.(); onform?.(id); void tick().then(() => { if (sel === id) bring(id, 'smooth', 'top'); }); });
</script>

{#snippet plus(at: Put | null)}{#if at && edit && onadd}{@const words = plusWords(graph, at)}<div class="fl-plus" role="button" tabindex="0" data-plus aria-label={words} title={words} onclick={() => onadd?.(at)} onkeydown={pressed(() => onadd?.(at))}><i><Icon name="plus" size="s" /></i></div>{/if}{/snippet}

{#snippet one(s: Step, at: Put | null, deep: number)}
  {@const line = edit ? lineOf(s) : ''}
  {@const bad = edit ? f.fault(s.id, false, heads.has(s.id) ? '' : 'unreached') : ''}
  {@const shown = open === s.id}
  {@const look = f.look(s.id)}
  {@const k = saysOf(s, look, shown)}
  {@const { text, was } = textOf(s, k, shown)}
  {@const dull = !edit && mute(s)}
  <div class="fl-one" role="listitem" class:open={shown} class:pick={sel === s.id} class:lit={lit === s.id} data-tone={edit ? undefined : k.tone} style:--out={shown ? `${Math.min(deep, DEEP) * IN}px` : undefined}>
    <div class="fl-row-s">
      <div class="fl-p" class:alone={edit && !line && !text && !bad} class:dull data-step={s.id} data-kind={s.kind} data-tone={edit ? 'rest' : k.tone} data-fault={bad ? '' : undefined} style:--k="var({TINT[s.kind] ?? '--fg-3'})" {...dull ? {} : button(s, edit ? { ...k, line: '', foot: bad } : k, shown)}>
        <span class="fl-sq" class:fl-face={s.kind === 'bot'}><StepIcon {s} ws={f.ws} px={26} /></span>
        <span class="fl-in">
          <b class="fl-n">{stepName(s)}</b>
          {#if line}<span class="fl-l">{line}</span>{/if}
          {#if edit}{#if text}<span class="fl-x">{text}</span>{/if}{#if bad}<span class="fl-bad">{bad}</span>{/if}
          {:else}
            <span class="fl-tail">
              {#if was}<span class="fl-was" aria-hidden="true"><span class="fl-x" bind:offsetHeight={tall[s.id]}>{was}</span></span>{/if}
              <span class="fl-now">{#if text}<span class="fl-x" style:--lines={was ? Math.max(1, Math.round((tall[s.id] ?? 2 * LINE) / LINE)) : undefined}>{text}</span>{/if}<StepState look={k} way={k === look ? '' : look.exit} wrap /></span>
            </span>
          {/if}
        </span>
        {#if !edit && !dull}<span class="fl-chev"><Icon name="chevD" size="s" /></span>{/if}
      </div>
      {@render plus(at)}
    </div>
    <!-- (keyed by the run: what was typed or unfolded at one is not carried to the next) -->
    {#if shown}{#key n}<section class="fl-what" data-flow-what={s.id} data-tone={k.tone} aria-label={stepName(s)}><StepRun {f} id={s.id} headless onform={toForm(s.id)} onanswer={answered} onread={mine} /></section>{/key}{/if}
  </div>
{/snippet}

<!-- the word of a way, how many steps were left out in it, whose it is -->
{#snippet word(w: Way, whose: string, left: number)}<span class="fl-words" aria-hidden={left ? undefined : 'true'}><b class="fl-way {w.exit}">{wayWords(w)}</b>{#if left}{' '}<span class="fl-of fl-left">· {t('fl.sp.missed', { n: left })}</span>{/if}{#if whose}{' '}<span class="fl-of">{whose}</span>{/if}</span>{/snippet}

<!-- `out` — the row stands in a way nobody went: what is said in it before its first step is pale too -->
{#snippet rows(l: Line[], deep: number, out: boolean)}
  {#each l as x, i (keyOfLine(x))}
    {#if x.t === 'step'}{@render one(steps.get(x.id)!, x.plus, deep)}
    {:else if x.t === 'ways'}
      <div role="listitem">
        {#each x.ways as w (w.key)}
          {@const pale = idle(x.of) || passedBy(x.of, w)}
          {@const left = missed(x.of, w)}
          {@const shut = left > 0 && folded(w)}
          {@const whose = whoseOf(x.of, w, deep)}
          <div class="fl-way-s" class:flat={deep >= DEEP} class:passed={pale} role="group" aria-label={[w.exit ? t(w.exit === 'yes' ? 'fl.add.yes' : 'fl.add.no') : wayWords(w), whose].filter(Boolean).join(' ')} data-exit={w.exit || undefined} data-way={w.exit || w.n} data-deep={deep + 1}>
            {#if left}<div class="fl-row-s fl-head fl-fold" role="button" tabindex="0" data-fold aria-expanded={!shut} onclick={() => fold(w)} onkeydown={pressed(() => fold(w))}>{@render word(w, whose, left)}<span class="fl-chev"><Icon name="chevD" size="s" /></span></div>
            {:else}<div class="fl-row-s fl-head">{@render word(w, whose, 0)}{@render plus(w.plus)}</div>{/if}
            {#if !shut}<div role="list">{@render rows(w.lines, deep + 1, pale)}</div>{/if}
          </div>
        {/each}
      </div>
    {:else if x.t === 'then'}<div class="fl-row-s fl-head" role="listitem"><span class="fl-words"><b class="fl-way" class:pale={paleAt(l, i, out)} data-say="then">{thenWords(x.all)}</b></span>{@render plus(x.plus)}</div>
    {:else if x.t === 'on'}{@const to = x.id}<div class="fl-row-s" role="listitem"><div class="fl-say go" class:pale={paleAt(l, i, out)} role="button" tabindex="0" data-say="on" data-on={to} class:down={x.down} onclick={() => find(to)} onkeydown={pressed(() => find(to))}><i><Icon name="cornerUp" size="s" /></i><span>{t('fl.sp.on', { step: stepName(steps.get(to)!) })}</span></div>{@render plus(x.plus)}</div>
    {:else if x.t === 'back'}{@const a = x.a}{@const tone = edit ? '' : ringTone(f, a)}<div class="fl-row-s" role="listitem"><div class="fl-say go fl-back" class:pale={paleAt(l, i, out)} role="button" tabindex="0" data-say="back" data-back={keyOf(a)} data-went={tone || undefined} onclick={() => onring?.(keyOf(a))} onkeydown={pressed(() => onring?.(keyOf(a)))}><i aria-hidden="true">↺</i><span>{backTo(graph, a)}{' · '}<b>{ringWords(f, a)}</b></span></div>{@render plus(x.plus)}</div>
    {:else}<div class="fl-row-s" role="listitem"><span class="fl-say" class:pale={paleAt(l, i, out)} data-say="end">{t('fl.sp.end')}</span></div>{/if}
  {/each}
{/snippet}

<div class="fl-steps" class:edit data-flow-list={mode} style:--in="{IN}px" bind:this={host}>
  {#if drawn.lines.length}<div class="card-s fl-list" role="list" aria-label={label || undefined}>{@render rows(drawn.lines, 0, false)}</div>{/if}
  {#if drawn.loose.length}
    <h2 class="h-sec fl-loose">{t('fl.sp.loose')}</h2>
    {#each drawn.loose as r (r[0].t === 'step' ? r[0].id : '')}<div class="card-s fl-list" role="list">{@render rows(r, 0, false)}</div>{/each}
  {/if}
</div>

<style>
  /* (`--in` — how far a way is moved in, its line included) */
  .fl-steps { flex: none; display: grid; grid-template-columns: minmax(0, 1fr); gap: 8px; padding: 4px 12px 4px; } :global([data-flow-page="strip"]) .fl-steps { padding-top: 12px; }
  .fl-list { min-width: 0; padding: 4px 0; }
  .fl-loose { margin: 10px 0 0; }

  /* ---- a row: what is pressed, and the "+" of the place behind it */
  .fl-one { position: relative; margin: 0 4px; border-radius: var(--r-2); }
  .fl-row-s { display: flex; align-items: center; min-width: 0; }
  .fl-p { flex: 1 1 0; min-width: 0; min-height: 52px; display: grid; grid-template-columns: 26px minmax(0, 1fr); gap: 0 10px; align-items: start; padding: 8px 4px 8px 6px; border-radius: var(--r-2); text-align: left; cursor: pointer; user-select: none; -webkit-user-select: none; -webkit-touch-callout: none; }
  /* (a name alone stands in the middle of its icon) */
  .fl-p.alone { min-height: 44px; align-items: center; } .alone > :is(.fl-sq, .fl-chev) { margin-top: 0; }
  .fl-steps:not(.edit) .fl-p { grid-template-columns: 26px minmax(0, 1fr) 22px; }
  .fl-p:not(.dull):active { background: var(--bg-3); } .fl-p.dull { cursor: default; user-select: text; -webkit-user-select: text; }
  @media (hover: hover) { .fl-p:not(.dull):hover { background: var(--bg-3); } }
  :is(.fl-p, .fl-fold):focus-visible { outline: 2px solid var(--accent); outline-offset: -2px; border-radius: var(--r-2); }
  .fl-sq { width: 26px; height: 26px; margin-top: 2px; border-radius: 7px; display: grid; place-items: center; color: var(--fg-1); background: color-mix(in srgb, var(--k) 24%, transparent); }
  .fl-sq.fl-face { background: none; }
  .fl-in { min-width: 0; display: grid; grid-template-columns: minmax(0, 1fr); align-content: start; }
  .fl-n { font-size: 13.5px; font-weight: 600; line-height: 18px; color: var(--fg-1); overflow-wrap: anywhere; }
  .fl-l { font-size: 12.5px; line-height: 17px; color: var(--fg-3); overflow-wrap: anywhere; }
  .fl-x { font-size: 13px; line-height: 18px; color: var(--fg-2); overflow: hidden; overflow-wrap: anywhere; display: -webkit-box; -webkit-box-orient: vertical; -webkit-line-clamp: var(--lines, 2); line-clamp: var(--lines, 2); }
  /* (what an agent answers takes the place of what it was told: that stands under it unseen and keeps the height of the row) */
  .fl-tail { display: grid; grid-template-columns: minmax(0, 1fr); align-items: start; } .fl-tail > * { grid-area: 1 / 1; min-width: 0; display: grid; grid-template-columns: minmax(0, 1fr); } .fl-was { visibility: hidden; padding-bottom: 18px; }
  .fl-bad { margin-top: 1px; font-size: 12px; line-height: 16px; color: var(--warn-text); overflow-wrap: anywhere; }
  /* (always there, empty where nothing is to be said: no row grows under the eyes while a run goes on) */
  .fl-now > :global(.fl-s) { margin-top: 1px; min-height: 17px; }
  .fl-chev { display: grid; place-items: center; width: 22px; height: 26px; margin-top: 2px; color: var(--fg-3); } .fl-chev > :global(svg) { transition: transform var(--dur); } .open .fl-chev > :global(svg), .fl-fold[aria-expanded="true"] > .fl-chev > :global(svg) { transform: rotate(180deg); }
  /* (44 px to the finger, 28 to the eye, in one column from the first row to the last) */
  .fl-plus { position: relative; z-index: 1; flex: none; display: grid; place-items: center; width: 44px; height: 44px; margin: -6px 0; border-radius: 50%; cursor: pointer; } .fl-one .fl-plus { margin-right: -4px; }
  .fl-plus > i { display: grid; place-items: center; width: 28px; height: 28px; border: 1px solid var(--line-2); border-radius: 50%; background: var(--bg-1); color: var(--fg-3); transition: color var(--dur), border-color var(--dur); }
  .fl-plus:active > i { background: var(--accent-soft); color: var(--accent); border-color: var(--accent); }
  @media (hover: hover) { .fl-plus:hover > i { color: var(--accent); border-color: var(--accent); } }
  .fl-plus:focus-visible { outline: 2px solid var(--accent); outline-offset: -7px; border-radius: 50%; }

  /* ---- a way: its word, and what stands in it behind a line at the left */
  /* (not a line of the palette: in "Retro Terminal" and "Contrast" those are as bright as the words) */
  .fl-way-s { --wire: color-mix(in srgb, var(--fg-3) 45%, transparent); position: relative; margin: 2px 0 6px calc(var(--in) - 2px); border-left: 2px solid var(--wire); } .fl-way-s[data-exit="yes"] { --wire: color-mix(in srgb, var(--ok) 50%, transparent); } .fl-way-s[data-exit="no"] { --wire: color-mix(in srgb, var(--bad) 50%, transparent); }
  .fl-way-s.flat { margin-left: 0; border-left: 0; }
  .fl-head { min-height: 32px; padding-left: 10px; }
  /* (a way that was not taken, all of it in one line) */
  .fl-fold { min-height: 44px; margin-right: 4px; padding-right: 4px; border-radius: var(--r-2); cursor: pointer; user-select: none; -webkit-user-select: none; } .fl-fold > .fl-chev { flex: none; margin-top: 0; } .fl-fold:active { background: var(--bg-3); } @media (hover: hover) { .fl-fold:hover { background: var(--bg-3); } }
  .fl-words { flex: 1 1 0; min-width: 0; padding: 5px 0; line-height: 18px; overflow-wrap: anywhere; } .fl-of { margin-left: 2px; font-size: 12.5px; color: var(--fg-3); } .fl-left { white-space: nowrap; }
  .fl-way { font-size: 13px; font-weight: 600; color: var(--fg-3); } .fl-way.yes { color: var(--ok-text); } .fl-way.no { color: var(--bad-text); }

  /* ---- words in the place of a step */
  .fl-say { flex: 1 1 0; min-width: 0; padding: 7px 8px 7px 10px; font-size: 12.5px; line-height: 17px; color: var(--fg-3); overflow-wrap: anywhere; }
  .fl-say.go { display: flex; align-items: center; gap: 10px; min-height: 44px; cursor: pointer; } .fl-say.go > i { flex: none; width: 26px; display: grid; place-items: center; } .fl-say.down > i { transform: scaleY(-1); } .fl-say.go > span { min-width: 0; text-decoration: underline dotted; text-underline-offset: 3px; }
  @media (hover: hover) { .fl-say.go:hover { color: var(--fg-1); } } .fl-say.go:focus-visible { outline: 2px solid var(--accent); outline-offset: -2px; }

  /* (an arrow back: pressed it shows its two fields, so nothing of it is underlined as a way to a row) */
  .fl-say.fl-back > i { font-style: normal; font-size: 16px; } .fl-say.fl-back > span { text-decoration: none; } .fl-say.fl-back b { font-weight: 600; font-variant-numeric: tabular-nums; } .fl-back[data-went="work"] :is(i, b) { color: var(--accent-text); } .fl-back[data-went="wait"] :is(i, b) { color: var(--warn-text); }

  /* ---- a run: what was not done is pale, what is open has a frame in the colour of its state */
  /* (each way and each word by itself: a step another way came to as well is bright wherever it stands. How many steps were left out is read in the colour of any grey word: it is pressed) */
  .fl-way-s.passed { --wire: color-mix(in srgb, var(--fg-3) 25%, transparent); } .passed > .fl-head .fl-way, .passed > .fl-head:not(.fl-fold[aria-expanded="false"]) .fl-of, .pale, .fl-p:is([data-tone="skip"], [data-tone="stop"], [data-tone="far"]) > * { opacity: .55; } .fl-one.open > .fl-row-s > .fl-p > * { opacity: 1; }
  .fl-one[data-tone="wait"] { --ring: var(--warn); } .fl-one[data-tone="fail"] { --ring: var(--bad); } .fl-one[data-tone="work"] { --ring: var(--accent); }
  /* What is open has the whole width of the box, however deep its row stands (`--out` — so far that is moved in): the row stays where it was, the text under it begins at the left edge and lies over the lines of the ways. */
  .fl-one.open { --fl-ground: var(--bg-1); background: var(--bg-1); margin-block: 4px; margin-left: calc(4px - var(--out, 0px)); outline: 1px solid var(--ring, var(--line-3)); outline-offset: -1px; } .fl-one.open > .fl-row-s { padding-left: var(--out, 0px); }
  /* (what waits for the owner or fell is found among the green ticks, open or not) */
  .fl-one:is([data-tone="wait"], [data-tone="fail"]) { outline: 1.5px solid var(--ring); outline-offset: -1px; }
  .fl-what { padding: 4px 12px 12px; min-width: 0; }
  .fl-one.pick:not(.open) { background: var(--accent-soft); } .fl-one::after { content: none; position: absolute; inset: 0; border: 1.5px solid color-mix(in srgb, var(--accent) 75%, transparent); border-radius: var(--r-2); pointer-events: none; } .fl-one:is(.pick:not(.open), .lit)::after { content: ''; }
  @media (prefers-reduced-motion: reduce) { .fl-chev > :global(svg) { transition: none; } }
</style>
