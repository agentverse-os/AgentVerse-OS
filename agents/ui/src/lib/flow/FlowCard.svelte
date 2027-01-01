<!-- One card of the canvas: the line above it — the icon, the name, the state of the run — and the box: the fields of the step, edited in place, the two rows of a
     condition, the foot. Where it stands, its ends and every gesture are FlowCanvas.svelte's; the fields are parts.svelte.ts's; what is said comes as a `Look`.
     Nothing here has a height of its own but the text of the fields: a run changes the line and the foot, and no card grows by it. -->
<script lang="ts">
  import { tick, untrack } from 'svelte';
  import Icon from '../Icon.svelte';
  import { t } from '../i18n';
  import { kindWord, oneLine, SIZE, stepName } from '../flowsLite';
  import type { OpenFlow } from './open.svelte';
  import { exitsOf, type Step } from './graph';
  import { partsOf, type Row, type WhenPart } from './parts.svelte';
  import { gistOf, speaks, watchWords, type Look } from './say';
  import HookField from './HookField.svelte';
  import StepIcon from './StepIcon.svelte';
  import TextField from './TextField.svelte';
  import WatchField from './WatchField.svelte';
  import WhenField from './WhenField.svelte';
  // `open` — the part that is open: `name`, the key of a text, `when`; `onpart(null)` closes it. `onopen` — what the step did, to the panel or the lower part.
  // An open text grows inside the card and pushes the rows under it down (TextField.svelte): a press on a row shuts it first, and what the row opens stands where the row is then.
  let { f, s, look, coarse, open, caret = null, onpart, onopen, onchat }: { f: OpenFlow; s: Step; look: Look; coarse: boolean; open: string | null; caret?: number | null; onpart: (key: string | null, caret?: number | null) => void; onopen?: () => void; onchat?: () => void } = $props();
  const known = $derived(['start', 'agent', 'bot', 'condition', 'ask', 'send'].includes(s.kind)), name = $derived(stepName(s));
  const parts = $derived(coarse || !known ? [] : partsOf(f, s)), gist = $derived(coarse && known ? gistOf(s, f.ws) : null);
  /** nothing is edited here: a past run, a scheme of a newer service */
  const still = $derived(f.locked !== ''), dim = $derived(look.tone === 'stop' || look.tone === 'skip' || look.tone === 'far');
  /** The buttons in the place of the foot, `main` — the one with a fill: what the service takes from this step now — or the way to it where something has to be read first: a text to approve, a sum, why it
   *  fell —, and the chat of an agent at work. What the service refused stands there in their place until the next press. */
  interface Act { key: string; words: string; main?: boolean; icon?: string; run: () => void }
  const acts = $derived.by((): Act[] => {
    const can = look.can, tone = look.tone, note = look.note, refused = look.foots === 'bad' && f.said?.step === s.id, off = coarse || still || refused, talk = !!onchat; if (off) return [];
    const say = (what: string, words: string, main = false): Act => ({ key: what, words, main, run: () => void f.answer(s.id, what) }), open = (words: string, main = false): Act => ({ key: 'open', words, main, run: () => onopen?.() });
    const chat = (main = false): Act[] => (talk ? [{ key: 'chat', words: t('item.openConv'), main, icon: tone === 'work' && note ? 'chat' : undefined, run: () => onchat?.() }] : []);
    if (tone === 'work') return chat(); if ((tone === 'fail' || tone === 'stop') && can.includes('retry')) return [say('retry', t('fl.a.retry'), true), ...(note ? [] : tone === 'fail' ? [open(t('fl.c.why'))] : chat())]; if (tone !== 'wait') return [];
    if (can.includes('allow') || can.includes('more')) return [open(t('agents.answer'), true)];
    // (the rounds of its circle are used up: as many again, or on by the one way out)
    if (can.includes('rounds')) return [say('rounds', t('fl.a.rounds', { n: f.stepRun(s.id)?.rounds?.add ?? '' }).trim(), true), ...(can.includes('go') ? [say('go', t('fl.a.go'))] : [])];
    const list = [...(can.includes('again') ? [say('again', t('fl.a.again'), true)] : []), ...(can.includes('yes') ? [say('yes', t('fl.a.yes'))] : []), ...(can.includes('no') ? [say('no', t('fl.a.no'))] : [])]; return list.length ? list : chat(true);
  });
  /** what the agent answered stands in a frame of its own: it is not one more note on the step */
  const answered = $derived(look.tone === 'done' && look.foots === 'said' && speaks(s.kind));
  /** what the row of a box says: "every day at 03:00", "branch main · no more than once in 10 minutes", "the
  address and its signature" */
  const boxed = (p: WhenPart): { words: string; icon: string } => (p.of === 'watch' ? { words: watchWords(s, f.ws), icon: 'settings' } : p.of === 'hook' ? { words: t('fl.hk.open'), icon: 'copy' } : { words: gistOf(s, f.ws).text, icon: 'calendar' });
  // (under a finger the text of the step stands on the card: a foot that says the same is not said twice — a sending says what went out, a question that waits is its own foot: there it
  // stands what a press on the card is for. On a card with fields those of a sending say at rest what will go; and what a question will do is not said of one that was answered)
  const foot = $derived(gist && look.foot === gist.text ? (look.tone === 'wait' ? t('agents.answer') : '') : !look.foots && ((!gist && s.kind === 'send') || (s.kind === 'ask' && look.tone === 'done')) ? '' : coarse && look.note && (look.tone === 'fail' || look.tone === 'stop') ? look.note : look.foot);
  const foots = $derived(coarse && look.note && foot === look.note ? 'warn' : look.foots);
  /** a fault is short on the card; the whole sentence is its `title` */
  const whole = $derived(!still && look.foots === 'warn' && look.foot === f.fault(s.id) ? f.fault(s.id, true) : '');
  const again = $derived(look.tone === 'pause' && !coarse && !still && look.can.includes('retry')), busy = $derived(f.answering !== '');

  async function press(p: Row, el: HTMLElement) { if (open) { onpart(null); await tick(); } p.open(el); }

  // ---- the name: a field in its own place; Enter and leaving it save, Escape brings the old one back
  let typed = $state(''), kept = true;
  // (a press elsewhere takes the field away before it loses the focus, and not every browser tells of it then: what was typed is kept when it goes)
  function take(el: HTMLInputElement) { kept = false; typed = untrack(() => oneLine(s.name, SIZE.name)); void tick().then(() => { el.focus({ preventScroll: true }); el.select(); }); return { destroy: () => named(true) }; }
  function named(keep: boolean) { if (kept) return; kept = true; const v = oneLine(typed, SIZE.name); if (keep && v !== oneLine(s.name, SIZE.name)) f.set(s.id, { name: v }); if (open === 'name') onpart(null); }
</script>

<div class="fl-cap" data-tone={look.tone} data-line>
  <StepIcon {s} ws={f.ws} px={18} />
  {#if open === 'name'}<input use:take class="fl-nm" data-part="name" aria-label={t('fl.f.name')} maxlength={SIZE.name} placeholder={name} bind:value={typed} enterkeyhint="done" autocomplete="off" spellcheck="false"
      onblur={() => named(true)} onkeydown={(e) => { if ((e.key === 'Enter' && !e.isComposing) || e.key === 'Escape') { e.preventDefault(); e.stopPropagation(); named(e.key === 'Enter'); } }} />
  {:else}<span class="fl-nm" data-name title={name}>{name}</span>{/if}
  {#if look.line || look.mark}<span class="fl-st" data-state>{#if look.mark === 'spin'}<span class="fl-spin"></span>{:else if look.mark && look.mark !== 'wait'}<Icon name={look.mark} size="s" />{/if}{#if look.line}<span>{look.line}</span>{/if}</span>{/if}
</div>
<div class="fl-box card-s" class:fl-dim={dim} class:fl-odd={!known} data-ring={look.tone === 'work' ? 'work' : look.tone === 'wait' ? 'wait' : look.tone === 'fail' ? 'bad' : undefined}>
  {#if parts.length}
    <div class="fl-fields" inert={still}>
      {#each parts as p, i (p.t === 'when' ? 'when' : p.key)}
        {#if p.t === 'text'}<div class="fl-tx" class:fl-gap={i > 0} class:fl-open={open === p.key} data-part={p.key} data-text><TextField {f} {s} text={p} open={open === p.key} caret={open === p.key ? caret : null} onclose={() => { if (open === p.key) onpart(null); }} /></div>
        {:else if p.t === 'row'}<!-- svelte-ignore a11y_click_events_have_key_events (Enter presses it too: the keys are the canvas's) --><div class="fl-rw" class:fl-gap={i > 0 && parts[i - 1].t === 'text'} class:fl-bad={p.bad} data-part={p.key} data-model-picker={p.key === 'engine' ? '' : undefined} role="button" tabindex="-1" aria-haspopup="menu" aria-label="{p.label}: {p.words}" title={p.words} onclick={(e) => press(p, e.currentTarget)}><Icon name={p.icon} size="s" /><span class="ell">{p.words}</span><Icon name="chevD" size="s" /></div>
        {:else}{@const b = boxed(p)}<div class="fl-rw" class:fl-two={p.of === 'watch'} data-part="when" role="button" tabindex="-1" aria-expanded={open === 'when'} aria-label="{p.label}: {b.words}" title={b.words}><Icon name={b.icon} size="s" /><span class="ell">{b.words}</span><Icon name="chevD" size="s" /></div>
          {#if open === 'when'}<div class="fl-pop card-s" data-pop>{#if p.of === 'watch'}<WatchField {f} {s} onclose={() => onpart(null)} />{:else if p.of === 'hook'}<HookField {f} onclose={() => onpart(null)} />{:else}<WhenField {f} {s} onclose={() => onpart(null)} />{/if}</div>{/if}{/if}
      {/each}
    </div>
  {:else if gist}
    <p class="fl-gist" class:fl-ph={!gist.text}>{gist.text || t(speaks(s.kind) ? 'fl.f.taskPh' : 'fl.f.questionPh')}</p>{#if gist.line}<p class="fl-how ell">{gist.line}</p>{/if}
  {:else if !known}<p class="fl-gist fl-ph">{kindWord(s.kind)}</p>{/if}
  {#if exitsOf(s.kind).length > 1}
    <div class="fl-ways">{#each ['yes', 'no'] as x (x)}<div class="fl-way" class:fl-off={look.exit !== '' && look.exit !== x} data-exit={x}><b>{t(`fl.sp.${x}`)}</b>{#if look.exit === x}<Icon name="check" size="s" />{/if}</div>{/each}</div>
  {/if}
  {#if acts.length}
    <div class="fl-foot fl-does" class:fl-hi={speaks(s.kind)} data-foot data-answer title={look.tone === 'work' ? undefined : look.foot}>{#if look.tone === 'work' && look.note}{@render old()}{/if}{#each acts as a (a.key)}<button type="button" class:primary={a.main} class:icon={!!a.icon} class:sm={!!a.icon} tabindex="-1" data-do={a.key} title={a.icon ? a.words : undefined} aria-label={a.icon ? a.words : undefined} disabled={busy && a.key !== 'open' && a.key !== 'chat'} onclick={(e) => { e.stopPropagation(); a.run(); }}>{#if a.icon}<Icon name={a.icon} size="s" />{:else}{a.words}{/if}</button>{/each}{#if look.tone !== 'work' && look.note && acts.length === 1}{@render old()}{/if}</div>
  {:else if answered}
    <div class="fl-foot fl-hi fl-ans" data-foot data-foots="said"><span title={foot}>{#if look.note}<em>{look.note}:</em>{' '}{/if}{foot}</span>{#if !coarse}<button type="button" class="ghost" tabindex="-1" data-do="whole" onclick={(e) => { e.stopPropagation(); onopen?.(); }}>{t('fl.c.whole')}<Icon name="chevR" size="s" /></button>{/if}</div>
  {:else if known || foot}
    <div class="fl-foot" class:fl-hi={speaks(s.kind)} data-foot data-foots={foots}><span title={whole || foot}>{foot}</span>{#if again}<button type="button" class="icon sm" tabindex="-1" data-do="retry" title={t('fl.a.now')} aria-label={t('fl.a.now')} disabled={busy} onclick={(e) => { e.stopPropagation(); void f.answer(s.id, 'retry'); }}><Icon name="repeat" size="s" /></button>{/if}</div>
  {/if}
</div>
{#snippet old()}<span class="fl-old" title={look.note}>{look.note}</span>{/snippet}

<style>
  .fl-cap { position: absolute; inset: -26px 0 auto; height: 20px; display: flex; align-items: center; gap: 4px; padding: 0 2px; font-size: 12.5px; line-height: 18px; color: var(--fg-2); white-space: nowrap; }
  /* (the words stand on the canvas: no dots run through them) */
  .fl-cap > :not(:global(.bot-ava)) { background: var(--bg-0); } .fl-cap > :global(svg) { opacity: .85; }
  .fl-nm { flex: 1 1 auto; min-width: 24px; font-weight: 600; overflow: hidden; text-overflow: ellipsis; }
  span.fl-nm { max-width: max-content; } /* (the name gives way, not the state) */ .fl-st { margin-left: auto; flex: none; max-width: 80%; min-width: 0; display: inline-flex; align-items: center; gap: 4px; font-size: 11.5px; font-variant-numeric: tabular-nums; color: var(--fg-3); }
  .fl-st > span:last-child { overflow: hidden; text-overflow: ellipsis; }
  .fl-cap[data-tone="done"] .fl-st { color: var(--ok-text); } .fl-cap[data-tone="work"] .fl-st { color: var(--accent-text); } .fl-cap:is([data-tone="wait"], [data-tone="pause"]) .fl-st { color: var(--warn-text); } .fl-cap[data-tone="fail"] .fl-st { color: var(--bad-text); }
  input.fl-nm { height: 22px !important; min-height: 0 !important; padding: 0 4px; margin: 0 -5px; font: inherit; font-weight: 600; color: var(--fg-1); background: var(--bg-4); border-radius: var(--r-1); }
  .fl-box { padding: 7px; }
  /* (not what can still be done with it) */
  .fl-box.fl-dim > :not(.fl-does, [data-foots="warn"]) { opacity: .55; } .fl-box.fl-odd { min-height: 60px; background: var(--bg-3); }
  /* the ring of a state; the chosen card has a frame of its own around it (FlowCanvas.svelte). Not a shadow: the retro schemes draw the edge of a card with it */
  .fl-box[data-ring] { outline: 2px solid var(--ring); outline-offset: 1px; } .fl-box[data-ring="work"] { --ring: var(--accent); animation: breathe 1.4s ease-in-out infinite; } .fl-box[data-ring="wait"] { --ring: var(--warn); } .fl-box[data-ring="bad"] { --ring: var(--bad); }
  @keyframes breathe { 50% { outline-color: color-mix(in srgb, var(--accent) 40%, transparent); } }
  .fl-fields { position: relative; }
  .fl-gap { margin-top: 4px; } .fl-tx { cursor: text; } .fl-tx.fl-open { position: relative; z-index: 2; user-select: text; -webkit-user-select: text; }
  .fl-rw { display: flex; align-items: center; gap: 7px; height: 28px; padding: 0 6px 0 8px; border-radius: var(--r-1); font-size: 12.5px; color: var(--fg-2); cursor: pointer; } .fl-rw > .ell { flex: 1; }
  .fl-rw > :global(svg) { color: var(--fg-3); } .fl-rw.fl-bad { color: var(--warn-text); }
  /* (what an event is looked for at, and how often: both are read on the card) */
  .fl-rw.fl-two { height: auto; min-height: 28px; padding-block: 5px; line-height: 17px; align-items: flex-start; } .fl-rw.fl-two > .ell { white-space: normal; display: -webkit-box; -webkit-box-orient: vertical; -webkit-line-clamp: 2; line-clamp: 2; overflow-wrap: anywhere; } .fl-rw.fl-two > :global(svg) { margin-top: 1px; }
  @media (hover: hover) { .fl-rw:hover { background: var(--bg-3); color: var(--fg-1); } }
  .fl-rw:focus-visible { outline-offset: -2px; }
  .fl-pop { position: absolute; z-index: 3; left: -8px; width: 240px; margin-top: 4px; box-shadow: var(--shadow-3); cursor: default; }
  .fl-ways { display: grid; gap: 4px; margin-top: 4px; }
  .fl-way { display: flex; align-items: center; justify-content: space-between; height: 26px; padding: 0 8px; border-radius: var(--r-1); background: var(--bg-4); font-size: 13px; transition: opacity .15s; } .fl-way.fl-off { opacity: .5; }
  .fl-way[data-exit="yes"] { color: var(--ok-text); } .fl-way[data-exit="no"] { color: var(--bad-text); } .fl-way b { font-weight: 600; }
  /* (one height whatever it says: two lines, of an agent the two lines of its answer in their frame) */
  .fl-foot { display: flex; align-items: center; gap: 6px; height: 36px; margin-top: 4px; padding: 0 8px; font-size: 12.5px; line-height: 17px; color: var(--fg-3); } .fl-foot.fl-hi { height: 46px; }
  .fl-foot > span { flex: 1; min-width: 0; display: -webkit-box; -webkit-box-orient: vertical; -webkit-line-clamp: 2; line-clamp: 2; overflow: hidden; overflow-wrap: anywhere; }
  .fl-foot[data-foots="said"] { color: var(--fg-2); } .fl-foot[data-foots="warn"] { color: var(--warn-text); } .fl-foot[data-foots="bad"] { color: var(--bad-text); }
  .fl-foot.fl-does { padding: 0 1px; gap: 6px; } .fl-foot button { height: 30px; min-height: 0 !important; min-width: 0 !important; } .fl-foot button.icon { width: 28px; height: 28px; flex: none; }
  .fl-foot.fl-does button:not(.icon) { flex: 1 1 auto; padding: 0 8px; font-size: 12.5px; border-radius: var(--r-1); } .fl-foot.fl-does:has(> .fl-old) > button:not(.icon) { flex: 0 0 auto; } .fl-foot > .fl-old { color: var(--warn-text); padding: 0 6px; }
  /* what the agent answered: the box of its own, in the colour of a text; at its end the way to the whole of it, over the end of the second line */
  .fl-foot.fl-ans { position: relative; padding: 5px 8px; align-items: flex-start; border: 1px solid var(--line-2); border-radius: 8px; color: var(--fg-1); cursor: pointer; } .fl-foot.fl-ans > span { color: inherit; } .fl-ans em { font-style: normal; color: var(--warn-text); }
  .fl-foot.fl-ans > button { position: absolute; right: 1px; bottom: 4px; height: 19px; padding: 0 5px 0 26px; gap: 1px; font-size: 12px; font-weight: 500; line-height: 17px; color: var(--accent-text); background: linear-gradient(to right, transparent, var(--bg-2) 22px); border: 0; border-radius: 0; } .fl-foot.fl-ans > button > :global(svg) { width: 12px; height: 12px; }
  @media (hover: hover) { .fl-foot.fl-ans:hover { border-color: var(--line-3); } .fl-foot.fl-ans > button:hover { background: linear-gradient(to right, transparent, var(--bg-2) 22px); color: var(--fg-1); } }
  .fl-gist, .fl-how { padding: 0 8px; } .fl-gist { margin-top: 1px; font-size: 13px; line-height: 18px; display: -webkit-box; -webkit-box-orient: vertical; -webkit-line-clamp: 3; line-clamp: 3; overflow: hidden; overflow-wrap: anywhere; white-space: pre-line; } .fl-gist.fl-ph { color: var(--fg-3); }
  .fl-how { margin-top: 3px; font-size: 12px; line-height: 17px; color: var(--fg-3); }
  @media (prefers-reduced-motion: reduce) { .fl-box[data-ring="work"] { animation: none; } .fl-way { transition: none; } }
</style>
