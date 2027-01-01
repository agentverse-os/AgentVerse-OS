<!-- A new step under a finger: a sheet with the kinds in three groups — who works, what decides, what delivers. What cannot stand at this place is dim and says
     why. A press adds the step and hands its id over; the grab strip above the title pulls the sheet down, a press outside, Escape and the browser's Back (the
     host's) close it. It is drawn in the app, on a layer under the messages; so it keeps the keyboard's focus in itself (the app is not made inert for it: that
     would make the sheet inert too). -->
<script lang="ts">
  import { onMount } from 'svelte';
  import Icon from '../Icon.svelte';
  import { t } from '../i18n';
  import { menu } from '../menu.svelte';
  import type { AddAt, OpenFlow } from './open.svelte';
  import { iconOf, placeWords } from './say';
  /** `ways` — it was opened from the list, where each way of an ordinary step has a word of its own */
  let { f, at, ways = false, onpick, onclose }: { f: OpenFlow; at: AddAt; ways?: boolean; onpick: (id: string) => void; onclose: () => void } = $props();
  const uid = $props.id();
  const GROUPS = [{ id: 'who', kinds: ['agent', 'bot'] }, { id: 'steer', kinds: ['condition', 'ask'] }, { id: 'out', kinds: ['send'] }];
  const offer = $derived(new Map(f.offer(at).map((o) => [o.kind, o.why])));

  /** "after 'Run the tests'", "after 'All passed?', on the answer 'no'", "after the fork, before
  'Commit'" */
  const place = $derived(f.graph ? placeWords(f.graph, at, ways) : '');

  let box = $state<HTMLDivElement | null>(null), over = false;
  function add(kind: string) {
    if (over || offer.get(kind)) return; const r = f.add(at, kind); if ('id' in r) { over = true; onpick(r.id); return; }
    // (another device has taken the place away meanwhile: there is nothing to add to)
    over = true; onclose();
  }

  // ---- pulled down by the strip over the title
  let pull = $state(0), live = $state(false), from = 0, since = 0, finger = -1;
  function down(e: PointerEvent) { if (e.button > 0) return; finger = e.pointerId; from = e.clientY; since = e.timeStamp; live = true; (e.currentTarget as HTMLElement).setPointerCapture(e.pointerId); }
  function move(e: PointerEvent) { if (live && e.pointerId === finger) pull = Math.max(0, e.clientY - from); }
  function up(e: PointerEvent, off = false) { if (!live || e.pointerId !== finger) return; live = false; const v = pull / Math.max(1, e.timeStamp - since); if (!off && (pull > 96 || (pull > 24 && v > 0.6))) onclose(); else pull = 0; }

  const targets = () => [...(box?.querySelectorAll<HTMLElement>('button') ?? [])];
  function keys(e: KeyboardEvent) {
    if (menu.open) return;
    if (e.key === 'Escape') { e.preventDefault(); e.stopPropagation(); onclose(); return; }
    const l = targets(), i = l.indexOf(document.activeElement as HTMLElement);
    if (e.key === 'ArrowDown' || e.key === 'ArrowUp') { e.preventDefault(); l[(i + (e.key === 'ArrowDown' ? 1 : i < 0 ? 0 : -1) + l.length) % l.length]?.focus(); return; }
    if (e.key === 'Tab' && (e.shiftKey ? i <= 0 : i === l.length - 1)) { e.preventDefault(); l.at(e.shiftKey ? -1 : 0)?.focus(); }
  }
  onMount(() => {
    // (the mark is for the messages, see the styles: a rule with `:has` in its place is asked anew at every change of the app, and a pulled card changes at every frame)
    const root = document.documentElement; root.toggleAttribute('data-flow-sheet', true);
    const was = document.activeElement instanceof HTMLElement ? document.activeElement : null, coarse = matchMedia('(pointer: coarse)').matches; (coarse ? box : targets()[0] ?? box)?.focus({ preventScroll: true });
    // (closed without a choice: back where the press was; after a choice the settings of the new step take the focus)
    return () => { root.removeAttribute('data-flow-sheet'); if (!over && was?.isConnected) queueMicrotask(() => { if (!document.activeElement || document.activeElement === document.body) was.focus({ preventScroll: true }); }); };
  });
</script>

<div class="fl-shade" role="presentation" style:opacity={pull ? Math.max(0.25, 1 - pull / 360) : undefined} onclick={onclose}></div>
<div bind:this={box} class="fl-add" class:fl-live={live} role="dialog" aria-modal="true" aria-labelledby="{uid}-t" tabindex="-1" data-flow-add style:transform={pull ? `translateY(${pull}px)` : undefined} onkeydown={keys}>
  <div class="fl-grip" role="presentation" onpointerdown={down} onpointermove={move} onpointerup={up} onpointercancel={(e) => up(e, true)}><span aria-hidden="true"></span></div>
  <div class="fl-add-top"><h2 id="{uid}-t">{t('fl.add.title')}</h2>{#if place}<p>{place}</p>{/if}</div>
  <div class="fl-add-list">
    {#each GROUPS as g (g.id)}
      <h3>{t(`fl.add.${g.id}`)}</h3>
      {#each g.kinds.filter((k) => offer.has(k)) as kind (kind)}
        {@const why = offer.get(kind) ?? ''}
        <button class="ghost fl-kind" class:fl-no={!!why} data-kind={kind} aria-disabled={why ? 'true' : undefined} onclick={() => add(kind)}>
          <span class="fl-sq" data-of={kind}><Icon name={iconOf({ kind })} /></span><span class="fl-kind-tx"><b>{t(`fl.k.${kind}`)}</b><span>{why || t(`fl.add.${kind}`)}</span></span>
        </button>
      {/each}
    {/each}
  </div>
</div>

<style>
  .fl-shade { position: fixed; inset: 0; z-index: 87; background: rgb(0 0 0 / .45); animation: fl-fade .2s ease-out; }
  .fl-add { position: fixed; z-index: 88; left: 0; right: 0; bottom: 0; display: grid; grid-template-columns: minmax(0, 1fr); grid-template-rows: auto auto minmax(0, 1fr); width: 100%; max-width: 600px; max-height: calc(min(100dvh, var(--app-h, 100dvh)) - var(--sat) - 24px); margin: 0 auto; padding: 0 var(--sar) var(--sab) var(--sal); background: var(--bg-2); border: 1px solid var(--line-2); border-bottom: 0; border-radius: 18px 18px 0 0; box-shadow: var(--shadow-3); outline: none; transition: transform var(--dur) ease-out; animation: fl-up .2s ease-out; }
  .fl-add.fl-live { transition: none; }
  .fl-grip { display: grid; place-items: center; height: 22px; touch-action: none; cursor: grab; }
  .fl-grip > span { width: 40px; height: 4px; border-radius: 4px; background: var(--line-3); }
  .fl-add-top { padding: 0 16px 6px; min-width: 0; }
  .fl-add-top h2 { font-size: 16px; font-weight: 650; }
  .fl-add-top p { margin-top: 1px; font-size: 12.5px; line-height: 17px; color: var(--fg-3); overflow-wrap: anywhere; }
  .fl-add-list { overflow: hidden auto; overscroll-behavior: contain; padding: 0 8px 12px; min-height: 0; }
  h3 { padding: 10px 8px 2px; font-size: 11.5px; font-weight: 600; letter-spacing: .06em; text-transform: uppercase; color: var(--fg-3); }
  .fl-kind { display: flex; align-items: center; justify-content: flex-start; gap: 12px; width: 100%; height: auto; min-height: 64px; padding: 8px; border-radius: var(--r-2); text-align: left; white-space: normal; color: var(--fg-1); }
  .fl-kind.fl-no { cursor: default; }
  .fl-kind.fl-no > .fl-sq, .fl-kind.fl-no b { opacity: .45; }
  .fl-sq { --k: var(--codex); display: grid; place-items: center; flex: none; width: 34px; height: 34px; border-radius: 9px; background: color-mix(in srgb, var(--k) 24%, transparent); color: var(--fg-1); }
  .fl-sq[data-of="bot"] { --k: var(--accent); } .fl-sq[data-of="condition"] { --k: var(--warn); } .fl-sq[data-of="ask"] { --k: var(--accent-2); } .fl-sq[data-of="send"] { --k: var(--ok); }
  .fl-kind-tx { display: grid; gap: 1px; min-width: 0; }
  .fl-kind-tx b { font-size: 15px; font-weight: 600; line-height: 20px; }
  .fl-kind-tx > span { font-size: 12.5px; font-weight: 400; line-height: 17px; color: var(--fg-3); overflow-wrap: anywhere; }
  @keyframes fl-up { from { opacity: 0; transform: translateY(32px); } }
  @keyframes fl-fade { from { opacity: 0; } }
  @media (prefers-reduced-motion: reduce) { .fl-add, .fl-shade { animation: none; } }
  /* (a message lies over what can be pressed here, for its nine seconds: it stands at the top while the sheet is open) */
  :global(:root[data-flow-sheet] .toasts) { top: calc(12px + var(--sat)); bottom: auto; align-content: start; }
  /* a folded screen: on the page or the half the strip is on, never across the fold */
  :global(:root[data-span="book"]) .fl-add { left: calc(var(--fold-x) + var(--fold-w)); max-width: none; width: auto; }
  :global(:root[data-span="tabletop"]) .fl-add { max-height: calc(100dvh - var(--fold-y) - var(--fold-h) - 8px); }
</style>
