<script module lang="ts">
  import type { Adapter } from './adapters';
  import type { Caps } from './api';
  export interface ModePanelProps {
    adapter: Adapter;
    caps: Caps | null;
    /** What the core reports now. The form follows these while it is open: a change made elsewhere shows up in it. */
    mode: string;
    cacheTtl: string | null;
    /** Grows with every request to show the form: asking again while it is open still moves the focus into it. */
    ask: number;
    /** The composer the form was opened from: the popover stands above it. */
    anchor: HTMLElement | null;
    /** The two requests to the core. A rejected promise is an error to show in the form. */
    setMode: (value: string) => Promise<unknown>;
    setCache: (value: string | null) => Promise<unknown>;
    /** The way out of a bypass the workspace policy forbids: Settings → Permissions. */
    toPermissions: () => void;
    /** An error of a request that was answered after the form had been closed. */
    lateError?: (message: string) => void;
    onclose: () => void;
  }
</script>

<script lang="ts">
  // The "Mode" form (the effort and the speed moved into the model picker): one form for every engine, made of sections — a section is there when the engine has the
  // setting. It is drawn above the whole app (mounted into the app root by modePanel.svelte.ts): a conversation card on the canvas has `overflow` and
  // `container-type`, a fixed box inside it is cut by the card. On a phone, a foldable and a low screen it is a sheet at the bottom of the screen, elsewhere a
  // popover above the composer.
  import { onMount, tick, untrack } from 'svelte';
  import { t } from './i18n';
  import Icon from './Icon.svelte';
  import { modalLayer } from './ui/dialog';
  import { safeInsets } from './safeArea';
  import { fold } from './fold.svelte';

  let { adapter, caps, mode, cacheTtl, ask, anchor, setMode, setCache, toPermissions, lateError, onclose }: ModePanelProps = $props();
  const uid = $props.id();

  // A sheet where the hand is at the bottom of the screen and a popover above the composer has nowhere to grow: a phone, a
  // touch screen up to a small tablet (an unfolded foldable), a low screen (a phone on its side, a half-folded foldable).
  // The query is watched: turning the phone or unfolding it changes the form while it is open.
  const SHEET = '(max-width: 599px), (pointer: coarse) and (max-width: 1099px), (max-height: 520px)';
  const media = typeof matchMedia === 'function' ? matchMedia(SHEET) : null;
  let sheet = $state(media?.matches ?? false);

  let root = $state<HTMLDivElement | undefined>(undefined);
  let body = $state<HTMLDivElement | undefined>(undefined);
  let inner = $state<HTMLDivElement | undefined>(undefined);

  // ---- what the engine has
  type Kind = 'ask' | 'edit' | 'plan' | 'auto' | 'free' | 'danger';
  const ICON: Record<Kind, string> = { ask: 'shield', edit: 'edit', plan: 'eye', auto: 'sparkles', free: 'zap', danger: 'alert' };
  /** What a mode is, by its id: its icon, and the warning colour of a mode that skips every permission check. The ids are
   *  the engines' own; Antigravity names its skip-everything mode "auto". An unknown id is drawn as an asking mode. */
  function kindOf(value: string): Kind {
    if (value === 'bypassPermissions' || value === 'yolo' || (adapter.id === 'antigravity' && value === 'auto')) return 'danger';
    if (value === 'plan') return 'plan';
    if (value === 'auto') return 'auto';
    if (value === 'never' || value === 'dontAsk') return 'free';
    if (value === 'acceptEdits' || value === 'auto_edit' || value === 'autoEdit') return 'edit';
    return 'ask';
  }
  const modes = $derived(adapter.modes(caps).filter(m => !m.hidden));
  // Claude Code's bypass under a workspace policy that forbids it is not an option but a way to the setting
  const barred = (value: string) => value === 'bypassPermissions' && caps?.bypass_allowed === false;
  const choices = $derived(modes.filter(m => !barred(m.value)));
  const locked = $derived(modes.filter(m => barred(m.value)));
  const hasCache = $derived(adapter.id === 'claude');
  const side = $derived(hasCache);
  const TTLS = ['auto', '5m', '1h'] as const;
  const TTL_NOTE: Record<string, string> = { auto: 'mp.cacheAuto', '5m': 'mp.cache5m', '1h': 'mp.cache1h' };

  // ---- a tap is marked at once
  // What was picked stands in for the reported value until the request ends: on a slow network the tap is seen to be taken.
  // The composer takes the new value over before its request resolves, so the reported value is already the new one when
  // the pick is dropped; on an error the pick is dropped too and the form goes back to what the core has.
  type Field = 'mode' | 'cache';
  let pick = $state<Partial<Record<Field, { value: string | null }>>>({});
  const turn: Record<Field, number> = { mode: 0, cache: 0 };
  let error = $state('');
  let gone = false;
  async function send(field: Field, value: string | null, request: () => Promise<unknown>) {
    const n = ++turn[field]; pick[field] = { value }; error = '';
    try { await request(); }
    catch (e) {
      const message = e instanceof Error ? e.message : String(e);
      // only the last tap on a control speaks for it; an answer that comes after the form is closed goes to the composer
      if (gone) lateError?.(message); else if (n === turn[field]) error = message;
    } finally { if (n === turn[field]) delete pick[field]; }
  }
  const curMode = $derived(pick.mode ? pick.mode.value : mode);
  const curTtl = $derived((pick.cache ? pick.cache.value : cacheTtl) ?? 'auto');
  // A tap on what is already chosen sends nothing: every request leaves a line in the conversation
  function chooseMode(value: string) { if (value !== curMode) send('mode', value, () => setMode(value)); }
  function chooseTtl(value: string) { if (value !== curTtl) send('cache', value, () => setCache(value === 'auto' ? null : value)); }


  // ---- keyboard: radio groups
  // One tab stop per group, the arrows move the focus inside it, Space or Enter chooses. Choosing does not follow the focus:
  // every choice is a request to the core, and walking the list of modes must not switch a bypass on in passing.
  let rove = $state<Partial<Record<Field, string>>>({});
  const stopOf = (values: string[], ...wanted: (string | null | undefined)[]) => wanted.find(v => v != null && values.includes(v)) ?? values[0];
  const stops = $derived({
    mode: stopOf(choices.map(m => m.value), rove.mode, curMode),
    cache: stopOf([...TTLS], rove.cache, curTtl),
  });
  function groupKeys(e: KeyboardEvent) {
    if (!['ArrowDown', 'ArrowRight', 'ArrowUp', 'ArrowLeft', 'Home', 'End'].includes(e.key)) return;
    const items = Array.from((e.currentTarget as HTMLElement).querySelectorAll<HTMLElement>('[role="radio"]'));
    const at = items.indexOf(document.activeElement as HTMLElement); if (at < 0) return;
    e.preventDefault(); e.stopPropagation();
    const step = e.key === 'ArrowDown' || e.key === 'ArrowRight' ? 1 : -1;
    items[e.key === 'Home' ? 0 : e.key === 'End' ? items.length - 1 : (at + step + items.length) % items.length].focus();
  }
  /** The tab stop goes back to the chosen item once the focus has left the group. */
  function groupLeft(e: FocusEvent, field: Field) { if (!(e.currentTarget as HTMLElement).contains(e.relatedTarget as Node | null)) delete rove[field]; }

  // ---- keyboard: the form
  const tabbables = () => Array.from(root?.querySelectorAll<HTMLElement>('button, [href], [tabindex]') ?? []).filter(el => el !== root && el.tabIndex >= 0 && !(el as HTMLButtonElement).disabled && el.getClientRects().length > 0);
  function keys(e: KeyboardEvent) {
    if (e.key === 'Escape') { e.preventDefault(); e.stopPropagation(); onclose(); return; }
    if (e.key !== 'Tab') return;
    // Tab stays inside: the form stands at the end of the page, after it there is only the browser's own chrome
    const list = tabbables(); const first = list[0], last = list[list.length - 1]; const at = document.activeElement;
    if (!first) { e.preventDefault(); root?.focus(); return; }
    if (e.shiftKey ? at === first || at === root : at === last) { e.preventDefault(); (e.shiftKey ? last : first).focus(); }
  }
  /** Keys pressed while the focus is not in the form — the control that held it is gone, or a popover lost it to the app. */
  function strayKeys(e: KeyboardEvent) {
    if (e.key !== 'Escape' && e.key !== 'Tab') return;
    const at = e.target instanceof Element ? e.target : null;
    if (!root || (at && root.contains(at))) return;
    if (at?.closest('[role="dialog"], [role="menu"]')) return;   // another layer is above and the keys are its own
    // Esc closes the form first, whatever the composer would do with it (it stops the turn)
    if (e.key === 'Escape') { e.preventDefault(); e.stopPropagation(); onclose(); return; }
    const held = document.activeElement;
    if (sheet || !held || held === document.body) { e.preventDefault(); const list = tabbables(); (list[e.shiftKey ? list.length - 1 : 0] ?? root).focus(); }
  }

  // ---- the focus on opening
  // Into the form, to the chosen mode. Runs again when a button of the composer asks for the form while it is open.
  $effect(() => {
    void ask;
    tick().then(() => {
      if (!root) return;
      (root.querySelector<HTMLElement>('[role="radio"][tabindex="0"]') ?? root).focus({ preventScroll: true });
      if (body) body.scrollTop = 0;
    });
  });

  // ---- a sheet is modal, a popover is not
  // Under a sheet the app is covered by the backdrop and taken out of reach of the keyboard and of a screen reader. A popover
  // leaves the app alive: a click beside it closes it and still does what it was aimed at, as the old popup did.
  $effect(() => { if (!sheet || !root) return; return modalLayer(root); });
  function outside(e: PointerEvent) {
    if (sheet) return;   // the backdrop takes it
    const at = e.target instanceof Element ? e.target : null;
    if (!at || root?.contains(at)) return;
    // the buttons of this composer that open the form decide for themselves: the same one closes it, the other one shows its section
    if (anchor?.contains(at) && at.closest('[data-mode-panel]')) return;
    onclose();
  }

  // ---- the popover: above the composer, inside the screen
  let spot = $state<{ left: number; top: number; height: number } | null>(null);
  let flowT = 0;
  function flow() {
    if (sheet || !root || !body) return;
    // (the window less what a notch and the home bar take: the popover keeps clear of them as the frame does)
    const s = safeInsets(); const vw = document.documentElement.clientWidth - s.right, vh = window.innerHeight - s.bottom;
    const EDGE = 8, GAP = 6, TOP = EDGE + s.top, LEFT = EDGE + s.left;
    const frame = root.offsetHeight - body.clientHeight;   // the header, the error line, the borders
    const height = Math.min(frame + body.scrollHeight, vh - TOP - EDGE);
    const rect = anchor?.isConnected ? anchor.getBoundingClientRect() : null;
    const box = rect && rect.width > 0 ? rect : null;
    const width = root.offsetWidth;
    // Above the composer, then moved into the screen. Where the room above is short of the form (a low window, a card in
    // the first row of the canvas) the form comes down over the composer rather than lose its end to scrolling: it scrolls
    // inside only when the window itself is lower than the form.
    const top = Math.max(TOP, Math.min((box ? box.top - GAP : vh - EDGE) - height, vh - EDGE - height));
    // a fold: the popover stays on the page of its button
    let lo = LEFT, hi = vw - EDGE;
    if (fold.span === 'book' && box) { if (box.left + box.width / 2 < fold.at + fold.size / 2) hi = Math.min(hi, fold.at - EDGE); else lo = Math.max(lo, fold.at + fold.size + EDGE); }
    const left = Math.max(lo, Math.min(box ? box.left + GAP : (vw - width) / 2, hi - width));
    if (!spot || spot.left !== left || spot.top !== top || spot.height !== height) spot = { left, top, height };
  }
  const queueFlow = () => { cancelAnimationFrame(flowT); flowT = requestAnimationFrame(flow); };
  // the canvas scrolls under the popover, the window is resized: the popover follows its composer
  const onScroll = (e: Event) => { if (!(e.target instanceof Node && root?.contains(e.target))) queueFlow(); };
  $effect(() => {
    const el = inner, a = anchor; if (sheet || !el) return;
    void error;   // the error line takes room from the list
    const ro = new ResizeObserver(queueFlow); ro.observe(el); if (a) ro.observe(a);
    untrack(flow);   // placed before the first paint; `flow` reads what it writes, hence untracked
    return () => ro.disconnect();
  });

  // ---- the sheet: pulled down by its header
  let drag = $state<{ y: number; live: boolean } | null>(null);
  let dragFrom = 0, dragAt = 0, dragId = -1;
  function grab(e: PointerEvent) {
    if (!sheet || e.button > 0 || (e.target instanceof Element && e.target.closest('button'))) return;
    dragId = e.pointerId; dragFrom = e.clientY; dragAt = e.timeStamp; drag = { y: 0, live: true };
    (e.currentTarget as HTMLElement).setPointerCapture(e.pointerId);
  }
  function pull(e: PointerEvent) { if (drag?.live && e.pointerId === dragId) drag = { y: Math.max(0, e.clientY - dragFrom), live: true }; }
  function release(e: PointerEvent, cancelled = false) {
    if (!drag?.live || e.pointerId !== dragId) return;
    const y = drag.y, speed = y / Math.max(1, e.timeStamp - dragAt);
    // far enough, or a short quick flick: the sheet leaves; otherwise it settles back
    if (!cancelled && (y > 96 || (y > 24 && speed > 0.6))) onclose(); else drag = y ? { y: 0, live: false } : null;
  }

  onMount(() => {
    const onMedia = () => { sheet = media?.matches ?? false; drag = null; };
    media?.addEventListener('change', onMedia);
    window.addEventListener('pointerdown', outside, true);
    window.addEventListener('keydown', strayKeys, true);
    window.addEventListener('resize', queueFlow);
    window.addEventListener('scroll', onScroll, true);
    return () => {
      gone = true; cancelAnimationFrame(flowT);
      media?.removeEventListener('change', onMedia);
      window.removeEventListener('pointerdown', outside, true);
      window.removeEventListener('keydown', strayKeys, true);
      window.removeEventListener('resize', queueFlow);
      window.removeEventListener('scroll', onScroll, true);
    };
  });
</script>

{#if sheet}<div class="mp-backdrop" role="presentation" style:opacity={drag ? Math.max(0.25, 1 - drag.y / 360) : undefined} onclick={onclose}></div>{/if}
<div bind:this={root} class="mode-panel" class:sheet class:pop={!sheet} class:solo={!side} class:settle={!!drag && !drag.live} class:unplaced={!sheet && !spot} role="dialog" aria-modal={sheet ? 'true' : undefined} aria-labelledby="{uid}-title" tabindex="-1" data-engine={adapter.id}
  style={sheet ? (drag ? `transform: translateY(${drag.y}px)` : undefined) : spot ? `left: ${spot.left}px; top: ${spot.top}px; max-height: ${spot.height}px` : undefined}
  onkeydown={keys} ontransitionend={(e) => { if (e.target === root && drag && !drag.live) drag = null; }}>
  <div class="mp-head" role="presentation" onpointerdown={grab} onpointermove={pull} onpointerup={release} onpointercancel={(e) => release(e, true)}>
    {#if sheet}<span class="mp-grab" aria-hidden="true"></span>{/if}
    <h2 class="mp-title" id="{uid}-title">{t('mp.mode')}</h2>
    <span class="mp-engine">{adapter.name}</span>
    <button class="mp-close" aria-label={t('common.close')} onclick={onclose}><Icon name="x" size="s" /></button>
  </div>
  {#if error}<div class="mp-error" role="alert"><Icon name="alert" size="s" /><span>{error}</span></div>{/if}
  <div class="mp-body" bind:this={body}>
    <div class="mp-in" class:split={side} bind:this={inner}>
      <section class="mp-sec" data-sec="mode">
        {#if side}<div class="mp-sh"><h3 id="{uid}-mode">{t('mp.mode')}</h3></div>{/if}
        {#if choices.length}
          <div class="mp-modes" role="radiogroup" aria-labelledby="{uid}-{side ? 'mode' : 'title'}" tabindex="-1" onkeydown={groupKeys} onfocusout={(e) => groupLeft(e, 'mode')}>
            {#each choices as m (m.value)}
              {@const on = curMode === m.value}
              <button class="mp-mode" class:on class:warn={kindOf(m.value) === 'danger'} class:wait={on && !!pick.mode} role="radio" aria-checked={on} data-mode={m.value} tabindex={stops.mode === m.value ? 0 : -1} onfocus={() => (rove.mode = m.value)} onclick={() => chooseMode(m.value)}>
                <span class="mp-ic"><Icon name={ICON[kindOf(m.value)]} size="s" /></span>
                <span class="mp-tx"><span class="mp-name">{m.label}</span>{#if m.hint}<span class="mp-desc">{m.hint}</span>{/if}</span>
                <span class="mp-mark">{#if on}{#if pick.mode}<span class="mp-spin"></span>{:else}<Icon name="check" size="s" />{/if}{/if}</span>
              </button>
            {/each}
          </div>
        {:else if !locked.length}<p class="mp-note">{t('mp.noModes')}</p>{/if}
        {#each locked as m (m.value)}
          <button class="mp-mode dis" data-mode={m.value} onclick={() => { onclose(); toPermissions(); }}>
            <span class="mp-ic"><Icon name="lock" size="s" /></span>
            <span class="mp-tx"><span class="mp-name">{m.label}</span><span class="mp-desc">{t('cmp.bypassBlocked')}</span></span>
            <span class="mp-mark"><Icon name="arrowUR" size="s" /></span>
          </button>
        {/each}
      </section>
      {#if side}
        <div class="mp-side">
          {#if hasCache}
            <section class="mp-sec" data-sec="cache">
              <div class="mp-sh"><h3 id="{uid}-cache">{t('cmp.cacheTtl')}</h3></div>
              <div class="mp-steps" role="radiogroup" aria-labelledby="{uid}-cache" aria-describedby="{uid}-cache-note" tabindex="-1" onkeydown={groupKeys} onfocusout={(e) => groupLeft(e, 'cache')}>
                <div class="mp-row" role="presentation">
                  {#each TTLS as v (v)}
                    <button class="mp-step" class:on={curTtl === v} class:wait={curTtl === v && !!pick.cache} role="radio" aria-checked={curTtl === v} data-ttl={v} tabindex={stops.cache === v ? 0 : -1} onfocus={() => (rove.cache = v)} onclick={() => chooseTtl(v)}>{v}</button>
                  {/each}
                </div>
              </div>
              <p class="mp-hint" id="{uid}-cache-note">{t(TTL_NOTE[curTtl] ?? 'mp.cacheAuto')}</p>
            </section>
          {/if}
        </div>
      {/if}
    </div>
  </div>
</div>

<style>
  /* Above the whole app. The popover stands with the menus, under the toasts; the sheet and its backdrop — with the "More"
     sheet, above them. */
  .mode-panel { position: fixed; z-index: 70; display: flex; flex-direction: column; align-items: stretch; min-width: 0; color: var(--fg-1); background: var(--bg-2); border: 1px solid var(--line-2); box-shadow: var(--shadow-3); container: modepanel / inline-size; outline: none; }
  .mode-panel.pop { width: min(480px, calc(100vw - 16px - var(--sal) - var(--sar))); border-radius: var(--r-3); animation: mp-pop var(--dur) ease-out; }
  /* Until its place above the composer is known the popover is not shown. Transparent, not hidden: a hidden box refuses the
     focus that is given to the form as it opens. */
  .mode-panel.unplaced { opacity: 0; animation: none; }
  /* As a sheet the root also has the class `sheet` — the tests tell the two forms by it. app.css gives that class to the
     "More" sheet, a full-screen layer, and its rules reach this element as well: the top edge and the alignment are taken
     back here (`top`, `align-items` above), the rest is overridden by the rules of the form itself.
     No taller than the screen that is really seen: `dvh` follows the browser's bars, --app-h (App.svelte) the keyboard where
     it covers the page instead of resizing it; the notch and the gesture bar are left out. A strip of the dimmed app stays
     above the sheet, as tall as a finger needs — the place to tap beside it when the sheet is as high as the screen. */
  .mode-panel.sheet { z-index: 96; top: auto; left: 0; right: 0; bottom: 0; width: 100%; max-width: 720px; margin: 0 auto; max-height: calc(min(100dvh, var(--app-h, 100dvh)) - env(safe-area-inset-top, 0px) - 44px); padding: 0 env(safe-area-inset-right, 0px) env(safe-area-inset-bottom, 0px) env(safe-area-inset-left, 0px); border-bottom: 0; border-radius: 18px 18px 0 0; animation: mp-up .2s ease-out; }
  /* one column of modes does not need the width of two */
  .mode-panel.sheet.solo { max-width: 520px; }
  .mode-panel.settle { transition: transform var(--dur) ease-out; }
  .mp-backdrop { position: fixed; inset: 0; z-index: 95; background: rgb(0 0 0 / .45); animation: mp-fade .2s ease-out; }
  @keyframes mp-pop { from { opacity: 0; transform: translateY(4px); } }
  @keyframes mp-up { from { opacity: 0; transform: translateY(32px); } }
  @keyframes mp-fade { from { opacity: 0; } }

  /* The header stays in place, what is under it scrolls */
  .mp-head { position: relative; display: flex; align-items: center; gap: 8px; flex: none; min-height: 40px; padding: 4px 6px 4px 18px; border-bottom: 1px solid var(--line-1); }
  .sheet .mp-head { min-height: 44px; padding: 14px 6px 6px 18px; touch-action: none; user-select: none; -webkit-user-select: none; cursor: grab; }
  .mp-grab { position: absolute; top: 7px; left: 50%; width: 40px; height: 4px; margin-left: -20px; border-radius: 4px; background: var(--line-3); }
  .mp-title { flex: 1 1 auto; min-width: 0; margin: 0; font-size: 14px; font-weight: 600; line-height: 1.3; overflow-wrap: anywhere; }
  .mp-engine { flex: 0 1 auto; min-width: 0; font-size: 12px; color: var(--fg-3); text-align: right; overflow-wrap: anywhere; }
  .mp-close { flex: none; width: 32px; height: 32px; padding: 0; border-color: transparent; border-radius: 8px; background: transparent; color: var(--fg-2); }
  .mp-error { display: flex; align-items: flex-start; gap: 8px; flex: none; max-height: 96px; margin: 8px 10px 0; padding: 8px 10px; overflow-y: auto; border: 1px solid rgb(242 109 109 / .35); border-radius: 8px; background: var(--bad-soft); color: var(--fg-1); font-size: 12.5px; line-height: 1.4; }
  .mp-error :global(svg) { margin-top: 2px; color: var(--bad); }
  .mp-error span { min-width: 0; overflow-wrap: anywhere; }
  .mp-body { position: relative; flex: 1 1 auto; min-height: 0; overflow: hidden auto; overscroll-behavior: contain; }
  .mp-in { display: grid; grid-template-columns: minmax(0, 1fr); padding: 2px 10px 10px; }
  .sheet .mp-in { padding-bottom: 12px; }
  .mp-side { min-width: 0; }
  /* A wide sheet (an unfolded foldable, a tablet, a phone on its side) is two columns: half the height */
  @container modepanel (min-width: 600px) {
    .mp-in.split { grid-template-columns: minmax(0, 1fr) minmax(0, 1fr); }
    .mp-in.split .mp-side { margin-left: 10px; padding-left: 10px; border-left: 1px solid var(--line-1); }
  }
  /* On a touch screen the "reset" link makes the header of "Effort" 44 px tall; next to "Mode" in two columns every header
     takes that height, so the two titles stand on one line. */
  @media (pointer: coarse) {
    @container modepanel (min-width: 600px) { .mp-in.split .mp-sh { min-height: 44px; } }
  }

  .mp-sec { min-width: 0; padding-top: 6px; }
  .mp-sh { display: flex; align-items: center; gap: 6px; min-height: 26px; padding: 0 8px; }
  .sheet .mp-sh { min-height: 28px; }
  .mp-sh h3 { flex: 1 1 auto; min-width: 0; margin: 0; font-size: 11.5px; font-weight: 600; letter-spacing: .06em; text-transform: uppercase; color: var(--fg-3); }
  .mp-note { margin: 0; padding: 6px 8px; font-size: 12.5px; color: var(--fg-3); }

  /* A mode: the whole row is pressed. Names and descriptions of ACP engines are the engines' own text: a long word breaks
     anywhere instead of widening the form. */
  .mp-modes { display: flex; flex-direction: column; gap: 2px; outline: none; }
  .mp-mode { display: grid; grid-template-columns: auto minmax(0, 1fr) 16px; align-items: center; justify-content: stretch; gap: 10px; width: 100%; height: auto; min-height: 40px; padding: 5px 8px; border: 0; border-radius: var(--r-2); background: transparent; color: var(--fg-1); text-align: left; white-space: normal; }
  .mp-modes + .mp-mode { margin-top: 2px; }
  /* `!important`: the rule of app.css that makes every button on a touch screen at least 44 px is important too */
  .sheet .mp-mode { min-height: 48px !important; padding: 8px; gap: 12px; }
  .mp-ic { display: grid; place-items: center; width: 28px; height: 28px; border-radius: 8px; background: var(--bg-3); color: var(--fg-2); }
  .sheet .mp-ic { width: 32px; height: 32px; border-radius: 9px; }
  .mp-tx { display: flex; flex-direction: column; gap: 1px; min-width: 0; }
  .mp-name { font-size: 13px; font-weight: 600; line-height: 1.3; overflow-wrap: anywhere; }
  /* Claude Code's modes are named with a capital letter, those of Codex and of the ACP engines without one: in one list
     they all begin the same way */
  .mp-name::first-letter { text-transform: uppercase; }
  .mp-desc { font-size: 11.5px; line-height: 1.35; color: var(--fg-3); overflow-wrap: anywhere; }
  .sheet .mp-name { font-size: 14px; }
  .sheet .mp-desc { font-size: 12px; }
  .mp-mark { display: grid; place-items: center; width: 16px; color: var(--fg-3); }
  .mp-mode.on { background: var(--accent-soft); }
  .mp-mode.on .mp-ic { background: rgb(var(--accent-rgb) / .2); color: var(--accent); }
  .mp-mode.on .mp-mark { color: var(--accent); }
  /* a mode that asks nothing at all is chosen in the warning colour, not in the accent */
  .mp-mode.on.warn { background: var(--warn-soft); }
  .mp-mode.on.warn .mp-ic { background: var(--warn-soft); color: var(--warn); }
  .mp-mode.on.warn .mp-mark { color: var(--warn); }
  .mp-mode.dis .mp-name, .mp-mode.dis .mp-ic { color: var(--fg-3); }
  .mp-spin { width: 12px; height: 12px; border: 2px solid currentColor; border-right-color: transparent; border-radius: 50%; animation: mp-spin .8s linear infinite; }
  @keyframes mp-spin { to { transform: rotate(360deg); } }

  /* Effort steps, cache values, service tiers: named cells in rows, one frame around them */
  .mp-steps { display: flex; flex-direction: column; overflow: hidden; border: 1px solid var(--line-3); border-radius: var(--r-2); background: var(--bg-4); outline: none; }
  .mp-row { display: flex; }
  .mp-step { flex: 1 1 0; min-width: 0; height: 32px; padding: 0 4px; border: 0; border-radius: 0; background: transparent; color: var(--fg-2); font-family: var(--mono); font-size: 11.5px; white-space: nowrap; }
  .mp-step + .mp-step { border-left: 1px solid var(--line-2); }
  .sheet .mp-step { height: 44px; font-size: 13px; }
  .mp-step.on { background: var(--accent); color: var(--accent-fg); font-weight: 600; }
  .mp-step.wait { animation: mp-wait 1s ease-in-out infinite; }
  @keyframes mp-wait { 50% { opacity: .6; } }
  /* The note speaks of the chosen value only and has room for two lines kept for it: the form does not jump when another
     value is chosen */
  .mp-hint { min-height: 2.7em; margin: 6px 8px 0; font-size: 12px; line-height: 1.35; color: var(--fg-3); overflow-wrap: anywhere; }

  .mp-mode:focus-visible, .mp-step:focus-visible { outline-offset: -2px; }
  .mp-step.on:focus-visible { outline-color: var(--fg-1); }
  /* A low screen — a phone on its side, a half-folded foldable, a phone with the keyboard up: every row counts. The
     description of a mode keeps to one line (the reason of a forbidden one stays whole: it tells the way out), the header
     gives up the strip above its title. In two columns the form then fits a screen 380 px high without scrolling. */
  @media (max-height: 520px) {
    /* no room for the strip above: on a wide low screen the sheet has the backdrop at its sides */
    .mode-panel.sheet { max-height: calc(min(100dvh, var(--app-h, 100dvh)) - env(safe-area-inset-top, 0px) - 8px); }
    .sheet .mp-head { min-height: 48px; padding-top: 2px; padding-bottom: 2px; }
    .sheet .mp-grab { top: 4px; }
    .sheet .mp-in { padding-bottom: 6px; }
    .sheet .mp-sec { padding-top: 4px; }
    .sheet .mp-hint { margin-top: 4px; }
    .sheet .mp-mode { padding-top: 6px; padding-bottom: 6px; }
    .sheet .mp-mode:not(.dis) .mp-desc { overflow: hidden; white-space: nowrap; text-overflow: ellipsis; }
  }
  @media (hover: hover) {
    .mp-close:hover { background: var(--bg-3); color: var(--fg-1); }
    .mp-mode:not(.on):hover { background: var(--bg-3); }
    .mp-step:not(.on):hover { color: var(--fg-1); background: rgb(var(--accent-rgb) / .1); }
  }
  /* Less motion asked for: nothing slides in or fades (the small ring of a request in flight keeps turning — it is the
     only sign that the tap is being carried out) */
  @media (prefers-reduced-motion: reduce) {
    .mode-panel.sheet, .mode-panel.pop, .mp-backdrop, .mp-step.wait { animation: none; }
    .mode-panel.settle { transition: none; }
  }
</style>
