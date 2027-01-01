<script lang="ts">
  // Canvas card: the header (status, agent, title, workspace, model, cost, actions), the body — session renderings
  // (Chat / Terminal / Files / Git), a resize corner, dragging by the header.
  import { ROW_UNIT, GRID_GAP, H_DEF, H_MIN, H_MAX, fineRows, fineRowsFor, ui, data, actions, key, same, titleOf, agentOf, dotOf, statusText, shortModel, costText, costHint, live, stopLabel, accountMenu, runnable, asleep, type Card } from '../state.svelte';
  import { dnd } from '../dnd.svelte';
  import { menu } from '../menu.svelte';
  import { notify } from '../notify.svelte';
  import { setContext } from 'svelte';
  import { BY_SCROLL, whenNear } from '../nearCards';
  import { t } from '../i18n';
  import Icon from '../Icon.svelte';
  import SessionPane from '../SessionPane.svelte';
  import type { SessionInfo } from '../api';
  import Mark from '../Mark.svelte';
  import { chatKey, marks } from '../readMarks.svelte';
  import Unseen from '../Unseen.svelte';
  /** `board` — the card stands on "By status" or "By workspace" (Boards.svelte): the same card, but its place is its state or its
   *  workspace — its head is not dragged and it takes no other card dropped on it */
  let { card, board = false }: { card: Card; board?: boolean } = $props();
  const info = $derived(data.infoOf(card));
  const s = $derived(card.kind === 'session' ? (info as SessionInfo | null) : null);
  const folded = $derived(ui.folded(card));
  //  how many of the grid's 6-px rows the card takes: an open one — its `h` rows of 100 px with their gaps, as before; a collapsed
  // one — what its own header needs, measured (under a finger it is 50 px, with a mouse 38, in a narrow card it has two lines, a
  // scheme may draw it otherwise). Until it is measured — the usual height of the pointer at hand. Only the height of a collapsed
  // card is kept: the open card's own height at the moment it collapses would give it the open card's rows for a frame (and, in a
  // frame of the canvas, make the frame learn its new height a frame late).
  let headH = $state(0);
  const headGuess = typeof matchMedia === 'function' && matchMedia('(pointer: coarse)').matches ? 50 : 38;
  const rows = $derived(folded ? fineRowsFor(headH || headGuess) : fineRows(card.h));
  function measureHead(el: HTMLElement) {
    if (typeof ResizeObserver !== 'function') return {};
    const ro = new ResizeObserver(() => { if (el.classList.contains('collapsed') && el.offsetHeight > 0 && el.offsetHeight !== headH) headH = el.offsetHeight; });
    // (the border box: a scheme that draws the card with a frame or a padding of its own changes that, not the content's box)
    ro.observe(el, { box: 'border-box' });
    return { destroy: () => ro.disconnect() };
  }
  //  the conversation is drawn when the card comes near the window, or at once when the owner picks the card, and stays drawn. One whose process is alive is drawn
  // wherever it is: its answers are read aloud as they come, and the screen is kept awake while it works
  const picked = $derived(!!ui.sel && same(ui.sel, card));
  const going = $derived(!!s?.alive);
  /** how many answers of it the owner has not seen — in place of the dot of a chat at rest, beside any other */
  const n = $derived(card.kind === 'session' ? marks.n(chatKey(card.project, card.id)) : 0);
  let near = $state(false), scrolledTo = false;
  $effect(() => { if (picked || going) near = true; });
  function watchNear(el: HTMLElement) { return { destroy: whenNear(el, (scrolled) => { near = true; scrolledTo = scrolled; }) }; }
  setContext(BY_SCROLL, () => scrolledTo && !picked);
  const touch = () => { scrolledTo = false; };
  let over = $state(false);
  // free resize by the corner: while the pointer is held, the size is computed from the card's top left corner
  let grip: { el: HTMLElement; left: number; top: number; colW: number; cols: number; was: number } | null = null;
  let sizing = $state<{ w: number; h: number } | null>(null);
  const px = (h: number) => h * ROW_UNIT + (h - 1) * GRID_GAP;
  function more(el: HTMLElement) {
    const dead = !live(info);
    menu.show(el, [
      { icon: 'max', label: t('sess.menu.expand'), on: () => ui.expand(card) },
      ...(card.kind === 'session' ? [{ icon: 'edit', label: t('sess.menu.rename'), on: () => actions.rename(card) }, ...marks.menuOf(card.project, s)] : []),
      ...(card.kind === 'session' ? [{ icon: 'bell', label: t('ntf.menuSession'), checked: notify.forSession(card.project, card.id).length > 0, on: () => notify.open({ scope: 'session', project: card.project, session: card.id, title: titleOf(card) }) }] : []),
      { icon: 'globe', label: t('browser.menuPreview'), checked: !!data.browserOf(card.project).preview, on: () => actions.togglePreview(card.project) },
      { icon: 'monitor', label: t('abrowser.menu'), checked: !!data.browserOf(card.project).agent, on: () => actions.toggleAgentBrowser(card.project) },
      { icon: 'wide', label: t('card.wider'), checked: card.w >= 2, on: () => ui.resize(card, card.w >= 2 ? 1 : 2) },
      { icon: 'tall', label: t('card.taller'), checked: card.h >= 8, on: () => ui.resize(card, undefined, card.h >= 8 ? H_DEF : 8) },
      // (a bot's conversation asleep is woken by the owner's message itself)
      ...(card.kind === 'session' && dead && runnable(info) && !asleep(info) ? [{ icon: 'play', label: t('sess.menu.resume'), on: () => actions.resume(card) }] : []),
      { icon: dead ? 'trash' : 'square', label: stopLabel(info, true), danger: dead, on: () => actions.stopOrRemove(card) },
      ...accountMenu(card),
      { sep: true }, { icon: 'x', label: t('sess.menu.remove'), on: () => ui.removeCard(card) },
    ]);
  }
  function drop(e: DragEvent) {
    if (board) return;
    e.preventDefault(); e.stopPropagation(); over = false; const r = dnd.ref; dnd.ref = null; if (!r || same(r, card)) return;
    if (!ui.onCanvas(r)) ui.addCard(r); ui.reorder(key(r), key(card));
  }
  function gripDown(e: PointerEvent) {
    const el = (e.currentTarget as HTMLElement).closest('.card') as HTMLElement | null; const canvas = el?.closest('.canvas, .group') as HTMLElement | null;
    if (!el || !canvas) return;
    const r = el.getBoundingClientRect();
    const cols = Math.max(1, getComputedStyle(canvas).gridTemplateColumns.split(' ').filter(Boolean).length);
    const colW = (canvas.clientWidth - GRID_GAP * (cols - 1)) / cols;
    grip = { el, left: r.left, top: r.top, colW, cols, was: card.w }; sizing = { w: card.w, h: card.h };
    (e.currentTarget as HTMLElement).setPointerCapture?.(e.pointerId); e.preventDefault(); e.stopPropagation();
  }
  function gripMove(e: PointerEvent) {
    if (!grip) return;
    const at = Math.max(1, Math.round((e.clientX - grip.left + GRID_GAP / 2) / (grip.colW + GRID_GAP)));
    // (the layout is one for the owner's devices: a card wider than the columns that stand here keeps its width while the corner is at the edge)
    const w = at >= grip.cols && grip.was > grip.cols ? grip.was : Math.min(grip.cols, at);
    const h = Math.min(H_MAX, Math.max(H_MIN, Math.round((e.clientY - grip.top + GRID_GAP / 2) / (ROW_UNIT + GRID_GAP))));
    if (w !== card.w || h !== card.h) ui.resize(card, w, h);
    sizing = { w, h };
  }
  function gripUp() { grip = null; sizing = null; }
</script>

<div class="card" class:sized={(card.w > 1 || card.h !== H_DEF) && !folded} class:w3={card.w >= 3 && !folded} class:sizing={!!sizing} use:measureHead use:watchNear style:grid-column={folded ? undefined : `span ${card.w}`} style:grid-row={`span ${rows}`} data-rows={folded ? undefined : card.h} class:collapsed={folded} class:active={picked} class:fresh={n > 0} class:drop-before={over} class:board data-card={key(card)} role="listitem"
  onpointerdowncapture={touch} onkeydowncapture={touch} onfocusin={() => (ui.sel = card)} ondragover={(e) => { if (dnd.ref && !board) { e.preventDefault(); e.stopPropagation(); over = true; } }} ondragleave={() => (over = false)} ondrop={drop}>
  <div class="c-head" draggable={board ? 'false' : 'true'} ondragstart={(e) => { dnd.ref = card; e.dataTransfer?.setData('text/plain', key(card)); (e.currentTarget as HTMLElement).closest('.card')?.classList.add('dragging'); }} ondragend={(e) => { dnd.ref = null; (e.currentTarget as HTMLElement).closest('.card')?.classList.remove('dragging'); }} role="presentation">
    <button class="fold" aria-label={folded ? t('card.unfold') : t('card.fold')} aria-expanded={!folded} data-tip={folded ? t('card.unfold') : t('card.fold')} onclick={(e) => { e.stopPropagation(); ui.toggleFold(card); }}><Icon name={folded ? 'chevronRight' : 'chevronDown'} size="s" /></button>
    {#if !board}<Icon name="drag" size="s" />{/if}{#if !n || !['', 'ok'].includes(dotOf(card))}<span class="dot {dotOf(card)}"></span>{/if}{#if n}<Unseen {n} />{/if}
    <span class="av {agentOf(card)}"><Icon name={agentOf(card) === 'shell' ? 'terminal' : agentOf(card)} size="s" /></span>
    {#if card.kind === 'session'}<Mark id={card.id} />{/if}
    <div class="c-mid"><button class="ttl card-select ghost" aria-pressed={!!ui.sel && same(ui.sel, card)} title={s?.label ? `${t('insp.autoTitle')}: ${s.title}` : undefined} onclick={() => { ui.sel = card; if (ui.isPhone) ui.toggleFold(card); }}><b>{titleOf(card)}</b><span>{card.project} · {s ? statusText(s) : info?.cwd ?? ''}</span></button><div class="meta">{#if s?.model}<span class="chip mono model">{shortModel(s.model)}</span>{/if}{#if s}<span class="chip num" title={costHint(s) || undefined} data-cost>{costText(s.usage)}</span>{/if}</div></div>
    <!-- under a finger the buttons that do not fit go to "⋯", where all of them are (`more`), one at a time as the card narrows —
         "Width", "Remove from canvas", "Height"; "Full screen" and "⋯" stay (app.css, "canvas and cards") -->
    <div class="acts">
      <button class="icon xs ghost opt wider" aria-label={t('card.wider')} data-tip={t('card.wider')} onclick={(e) => { e.stopPropagation(); ui.resize(card, card.w >= 2 ? 1 : 2); }}><Icon name="wide" size="s" /></button>
      <button class="icon xs ghost opt taller" aria-label={t('card.taller')} data-tip={t('card.taller')} onclick={(e) => { e.stopPropagation(); ui.resize(card, undefined, card.h >= 8 ? H_DEF : 8); }}><Icon name="tall" size="s" /></button>
      <button class="icon xs ghost expand-card" aria-label={t('card.expand')} data-tip={t('card.expand')} onclick={(e) => { e.stopPropagation(); ui.expand(card); }}><Icon name="max" size="s" /></button>
      <button class="icon xs ghost" aria-label={t('card.more')} data-tip={t('card.more')} onclick={(e) => { e.stopPropagation(); more(e.currentTarget as HTMLElement); }}><Icon name="more" size="s" /></button>
      <button class="icon xs ghost remove-card" aria-label={t('card.remove')} data-tip={t('card.remove')} onclick={(e) => { e.stopPropagation(); ui.removeCard(card); }}><Icon name="x" size="s" /></button>
    </div>
  </div>
  {#if !folded}<div class="c-body">
    {#if !info}<div class="muted sm" style="padding: 8px">{data.project(card.project)?.reachable === false ? t('agents.noAgentd') : t('agents.connecting')}</div>
    {:else if near || picked || going}<SessionPane project={card.project} id={card.id} kind={card.kind} cwd={info.cwd} onchange={() => { if (!data.hubLive) data.loadWs(); }} compact looked={picked} />{/if}
  </div>{/if}
  <button class="grip" aria-label={t('card.grip')} title={t('card.grip')} onkeydown={(e) => { if (e.key === 'ArrowRight' || e.key === 'ArrowLeft') { e.preventDefault(); ui.resize(card, card.w + (e.key === 'ArrowRight' ? 1 : -1)); } if (e.key === 'ArrowDown' || e.key === 'ArrowUp') { e.preventDefault(); ui.resize(card, undefined, card.h + (e.key === 'ArrowDown' ? 1 : -1)); } }} onpointerdown={gripDown} onpointermove={gripMove} onpointerup={gripUp} onpointercancel={gripUp}><Icon name="grip" size="s" /></button>
  {#if sizing}<span class="size-hint" aria-live="polite">{sizing.w} × {sizing.h} · {px(sizing.h)} px</span>{/if}
</div>

<style>
  /* on a board the card's place is its state or its workspace: its head is not dragged, so it has no hand (app.css `.c-head`) */
  .board .c-head, .board .c-head:active { cursor: default; }
</style>
