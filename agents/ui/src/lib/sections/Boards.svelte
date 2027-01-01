<script lang="ts">
  // "By status" and "By workspace": the cards of the canvas — the same `ui.cards`, the same card as on "Manual" — in groups one under another
  // (one of a single card beside the next such one, in the columns of the canvas: `.boards` of app.css), each group the grid of the canvas
  // (`.canvas.cN` there: its columns, the sizes of a card, the thresholds of its container, the step of its rows), so a card looks in a group as
  // it does on "Manual" at the same width. A card is not dragged here — its place is its state or its workspace —; a conversation dropped from
  // the tree is put on the canvas and stands in its group; the order inside a group is the owner's, and it is changed on "Manual" only. The
  // frames (`ui.groups`) are drawn on "Manual" only.
  //
  // A card that changes group is not made anew. The cards are made once, in the pool under the groups (one `{#each}` over the canvas), and
  // `place` moves their nodes into the grid of their group: `moveBefore` where the browser has it — the node keeps its focus and its frames —,
  // else `insertBefore`. (A `{#each}` a group would make the card anew whenever its state changes: the field's text, the feed's scroll, the open
  // tab and the terminal would go.) Before the groups are drawn anew, the cards of a group that goes away, or that changes its place, wait in the
  // pool (`$effect.pre`): Svelte takes a group out with what is in it. The scroll of the scrolling places of the cards that move (`SCROLLS`) is
  // read in one pass before they move and put back in one after — the page is laid out once a change, not once a card (55–100 ms a change of
  // state with 40 cards).
  //
  // The card the owner works with stays in the group it is drawn in — that card only; the others go to theirs. He works with it while he types in
  // it — a key or text in it (its field, its terminal, a key that goes through it), for 8 s after the last one, while the focus stays in it and
  // the page is seen —, while he holds the pointer on it, while text is selected in it, while its menu "⋯" is open, and while the focus is in its
  // frame ("Preview") where he went himself (a key there is not seen from here). A focus nobody gave holds nothing: the terminal takes it when
  // its socket opens (Term.svelte), the field keeps it after a message is sent. The dot and the words of state in the card's head stay true all
  // the while (the card reads its own state); it goes to its group when he is done. A change of arrangement lays every card out anew. The card
  // kept in its group keeps its place on the screen too: when a group above it comes or goes, the canvas is scrolled by as much.
  import { untrack } from 'svelte';
  import { ui, data, key, type Card as CardRef } from '../state.svelte';
  import { LANES, LANE_DOT, laneOf, plan, type Group, type Lane } from '../canvasBoards';
  import { dnd } from '../dnd.svelte';
  import { menu } from '../menu.svelte';
  import { t } from '../i18n';
  import { stepOfChat } from '../flowsLite';
  import { roomOfChat } from '../roomsLite';
  import Icon from '../Icon.svelte';
  import Card from './Card.svelte';

  let root = $state<HTMLElement>();
  let pool = $state<HTMLElement>();
  const uid = `lane-${Math.random().toString(36).slice(2, 8)}`;
  const byStatus = $derived(ui.canvasBy === 'status');
  /** the groups top to bottom: the states; the workspaces in the order of the tree (the workspace of a card the tree does not have —
   *  after them) */
  const ids = $derived<readonly string[]>(byStatus ? LANES : data.projects.map(p => p.name));
  const groupOf = (c: CardRef) => (byStatus ? laneOf(c.kind, data.infoOf(c)) : c.project);

  /** the key of the card of this board a node is in */
  function cardOf(n: EventTarget | Node | null | undefined): string | null {
    const el = n instanceof Element ? n : n instanceof Node ? n.parentElement : null;
    const c = el?.closest<HTMLElement>('.card[data-card]');
    return c && root?.contains(c) ? (c.dataset.card ?? null) : null;
  }
  const cardEl = (k: string) => root?.querySelector<HTMLElement>(`.card[data-card="${CSS.escape(k)}"]`) ?? null;
  /** how long a card is held after the last key the owner pressed in it */
  const HOLD_MS = 8000;
  /** the card typed in: a key or text in it, the last less than `HOLD_MS` ago, the focus still in it, the page seen */
  let typedIn = $state<string | null>(null);
  let typedTimer: ReturnType<typeof setTimeout> | undefined;
  /** the card the pointer is held on (its corner, a selection being made, a press on its head) */
  let pressedOn = $state<string | null>(null);
  /** the card whose frame has the focus, the owner having gone there: held while the focus is there, the window has it and the page
   *  is seen (looked at again every second) */
  let framedIn = $state<string | null>(null);
  let frameTimer: ReturnType<typeof setTimeout> | undefined;
  /** the card text is selected in (`selectionchange` — only when it is another card) */
  let selectedIn = $state<string | null>(null);
  function typed(e: Event) {
    if (!e.isTrusted) return;
    const k = cardOf(e.target); if (!k) return;
    if (typedIn !== k) typedIn = k;
    clearTimeout(typedTimer); typedTimer = setTimeout(() => (typedIn = null), HOLD_MS);
  }
  /** the focus left the card typed in — for another card, the page, another window, a frame —: he is done there */
  function left(e: FocusEvent) {
    if (typedIn && cardOf(e.target) === typedIn && cardOf(e.relatedTarget) !== typedIn) { clearTimeout(typedTimer); typedIn = null; }
  }
  function pressed(e: PointerEvent) { if (e.isTrusted) pressedOn = cardOf(e.target); }
  const letGo = () => { if (pressedOn) pressedOn = null; };
  const selCard = () => { const s = document.getSelection(); return s && s.rangeCount && !s.isCollapsed ? (cardOf(s.anchorNode) ?? cardOf(s.focusNode)) : null; };
  function selected() { const k = selCard(); if (k !== selectedIn) selectedIn = k; }
  /** the window lost the focus: to a frame of a card the owner went into (a press there marks this page as acted on too), or not */
  function toFrame() {
    setTimeout(() => {
      const a = document.activeElement, k = a instanceof HTMLIFrameElement ? cardOf(a) : null;
      if (!k || document.hidden || !((navigator.userActivation as UserActivation | undefined)?.isActive ?? true)) return;
      framedIn = k; watchFrame();
    });
  }
  function watchFrame() {
    clearTimeout(frameTimer);
    frameTimer = setTimeout(() => { const a = document.activeElement; if (framedIn && a instanceof HTMLIFrameElement && cardOf(a) === framedIn && document.hasFocus() && !document.hidden) watchFrame(); else framedIn = null; }, 1000);
  }
  /** the focus came back to the page from a frame */
  function back() { if (framedIn) { clearTimeout(frameTimer); framedIn = null; } }
  /** the page went out of sight (another tab, the window folded): nothing typed, pressed or in a frame is held */
  function seen() {
    if (!document.hidden) return;
    clearTimeout(typedTimer); clearTimeout(frameTimer); typedIn = null; framedIn = null; pressedOn = null;
  }
  $effect(() => () => { clearTimeout(typedTimer); clearTimeout(frameTimer); });
  /** the cards the owner works with now (the selection and the menu read as they are) */
  function hands(): string[] {
    void selectedIn;
    const m = menu.open && menu.anchor ? cardOf(menu.anchor) : null;
    return [...new Set([pressedOn, typedIn, framedIn, m, selCard()])].filter((k): k is string => !!k);
  }

  /** the group each card is drawn in, and the arrangement they are drawn for */
  let drawn = new Map<string, string>();
  let drawnBy = '';
  /** the cards held keep the group they are drawn in — in the arrangement they were drawn in only (a change of
   *  arrangement held the groups of the other one) */
  const groups = $derived.by(() => {
    const by = ui.canvasBy, h = hands();
    const held = drawnBy === by && h.length ? new Map(h.flatMap(k => (drawn.has(k) ? [[k, drawn.get(k)!] as [string, string]] : []))) : null;
    return plan(ui.cards, key, groupOf, ids, held);
  });
  /** the cards in an order of their own (by key): a change of the owner's order moves no node of the pool's `{#each}` */
  const made = $derived([...ui.cards].sort((a, b) => (key(a) < key(b) ? -1 : key(a) > key(b) ? 1 : 0)));

  /** The scrolling places of a card a move keeps: the feed, the field, the terminal, the lists and views of "Files" and "Git", the
   *  preview, the tabs. (A block of a message that scrolls in itself — a long code block, a table — keeps its scroll where `moveBefore`
   *  is and starts at its top again where it is not.) */
  const SCROLLS = '.log, textarea, .xterm-viewport, .list, .diff pre, .preview pre, .img, .pv-frame, .mp-body, .tab-list';
  type Kept = [Element, number, number][];
  /** the scroll of the cards about to move, read in one pass: the page is laid out once (reading the scroll lays it out) */
  function keep(els: Iterable<Element>): Kept {
    const out: Kept = [];
    for (const el of els) for (const e of el.querySelectorAll(SCROLLS)) { const top = e.scrollTop, left = e.scrollLeft; if (top || left) out.push([e, top, left]); }
    return out;
  }
  /** …and put back after the last move: a node taken out loses it, and so does one `moveBefore` moved twice before the page was laid
   *  out while the group it left went away (measured in Chromium: the feed from 140 px to 0) */
  function put(kept: Kept) { for (const [e, top, left] of kept) { if (e.scrollTop !== top) e.scrollTop = top; if (e.scrollLeft !== left) e.scrollLeft = left; } }
  /** Move a card's node. `moveBefore`, where the browser has it, keeps the focus and the frames of what is moved; `insertBefore` keeps
   *  neither. Nothing is read here: what is to be kept is read before the moves (`keep`) and put back after them (`put`). */
  function move(parent: HTMLElement, el: Element, before: Element | null) {
    const mb = (parent as HTMLElement & { moveBefore?: (node: Node, child: Node | null) => void }).moveBefore;
    if (typeof mb === 'function' && el.isConnected && parent.isConnected) { try { mb.call(parent, el, before); return; } catch { /* insertBefore below */ } }
    parent.insertBefore(el, before);
  }
  const grids = () => [...(root?.querySelectorAll<HTMLElement>('[data-lane-grid]') ?? [])];
  /** what the moves of a change put back: the scroll of the cards that moved, the place on the screen of the card held */
  let kept: Kept = [];
  let anchor: { el: HTMLElement; top: number } | null = null;
  // before the groups are drawn anew: the cards of a group that goes away or changes its place, and the cards that change group, wait
  // in the pool
  $effect.pre(() => {
    const next = groups;
    untrack(() => {
      if (!root || !pool) return;
      const want = new Map(next.flatMap(g => g.cards.map(c => [key(c), g.id] as const)));
      const ids = next.map(g => g.id);
      const shown = grids(), now = shown.map(g => g.dataset.laneGrid ?? '');
      const stay = now.filter(id => ids.includes(id));
      const reordered = stay.join('\n') !== ids.filter(id => stay.includes(id)).join('\n');
      const out: Element[] = [];
      for (const grid of shown) { const id = grid.dataset.laneGrid ?? ''; for (const el of grid.children) if (reordered || want.get((el as HTMLElement).dataset.card ?? '') !== id) out.push(el); }
      // the card under the owner's hands keeps its place on the screen when what is above it changes (not when the arrangement does:
      // then everything is laid out anew)
      anchor = null;
      if (drawnBy === ui.canvasBy && (out.length || now.join('\n') !== ids.join('\n') || pool.childElementCount > 1)) {
        const el = hands().map(cardEl).find((e): e is HTMLElement => !!e && !out.includes(e) && !!e.parentElement?.dataset.laneGrid);
        if (el) anchor = { el, top: el.getBoundingClientRect().top };
      }
      if (!out.length) return;
      kept = keep(out);
      for (const el of out) move(pool, el, null);
    });
  });
  // …and after: every card into the grid of its group, in the owner's order; then what is kept is put back
  $effect(() => {
    const gs = groups, by = ui.canvasBy;
    untrack(() => {
      place(gs);
      if (kept.length) { put(kept); kept = []; }
      if (anchor?.el.isConnected) {
        const d = anchor.el.getBoundingClientRect().top - anchor.top, scroller = root?.closest<HTMLElement>('.work-content');
        if (scroller && Math.abs(d) >= 1) scroller.scrollTop += d;
      }
      anchor = null;
      drawn = new Map(gs.flatMap(g => g.cards.map(c => [key(c), g.id] as const))); drawnBy = by;
    });
  });
  function place(gs: Group<CardRef>[]) {
    if (!root) return;
    const els = new Map<string, HTMLElement>();
    for (const el of root.querySelectorAll<HTMLElement>('.card[data-card]')) els.set(el.dataset.card ?? '', el);
    const byId = new Map(grids().map(g => [g.dataset.laneGrid ?? '', g]));
    // a grid whose cards stand in another order than the owner's (the canvas came anew from the core) moves them: their scroll first,
    // in the same one pass (the cards in the pool are new, or their scroll is kept already)
    const again: Element[] = [];
    for (const g of gs) {
      const grid = byId.get(g.id); if (!grid) continue;
      const mine = g.cards.map(c => els.get(key(c))).filter(el => el?.parentElement === grid);
      if (mine.length !== grid.childElementCount || mine.some((el, i) => grid.children[i] !== el)) again.push(...grid.children);
    }
    if (again.length) kept.push(...keep(again));
    for (const g of gs) {
      const grid = byId.get(g.id); if (!grid) continue;
      let at = grid.firstElementChild;
      for (const c of g.cards) { const el = els.get(key(c)); if (!el) continue; if (el === at) at = at.nextElementSibling; else move(grid, el, at); }
    }
  }
  type Ws = NonNullable<ReturnType<typeof data.project>>;
  /** the state of a workspace in the words of its row of the tree (Work.svelte): a stopped one says its status, a server of the owner's
   *  its own; a running one says nothing */
  function wsWord(p: Ws): string {
    if (p.status === 'running') return '';
    if (p.kind === 'host') return p.host_status === 'disabled' ? t('hosts.stDisabled') : p.status === 'pending' ? t('panel.hostPending') : t('panel.hostOffline');
    return p.status;
  }
  /** the dot of a workspace: one of its conversations waits for the owner (as the tree's row says: not the chat of a workflow's step, nor a bot's place in a room), it runs, or it does not */
  const wsDot = (p: Ws | undefined) => (!p || p.status !== 'running' || !p.reachable ? '' : p.sessions.some(s => s.status === 'waiting' && !stepOfChat(s) && roomOfChat(s) === null) ? 'waiting' : 'ok');
  function drop(e: DragEvent) {
    e.preventDefault(); const r = dnd.ref; dnd.ref = null; root?.classList.remove('drop-target');
    // a conversation of the tree is put on the canvas and stands in its group; one already on it stays where it is (the owner's order
    // changes on "Manual" only)
    if (r && !ui.onCanvas(r)) ui.addCard(r);
  }
</script>

<svelte:window onpointerup={letGo} onpointercancel={letGo} onblur={toFrame} onfocus={back} />
<svelte:document onvisibilitychange={seen} onselectionchange={selected} />
<!-- the keys and the pointer are seen on the way down (capture): the terminal keeps its keys from going up -->
<div class="boards c{ui.cols}" bind:this={root} data-by={ui.canvasBy} role="presentation" onkeydowncapture={typed} onbeforeinputcapture={typed}
  oncompositionupdatecapture={typed} onfocusout={left} onpointerdowncapture={pressed}
  ondragover={(e) => { if (dnd.ref) { e.preventDefault(); root?.classList.add('drop-target'); } }} ondragleave={() => root?.classList.remove('drop-target')} ondrop={drop}>
  {#each groups as g, i (g.id)}
    {@const p = byStatus ? undefined : data.project(g.id)}
    {@const word = p ? wsWord(p) : ''}
    <!-- the group is named by its heading, once: the heading is not said a second time, nor is the list of its cards named again -->
    <div class="lane" class:one={g.cards.length === 1} class:w2={g.cards.length === 1 && g.cards[0].w === 2} class:w3={g.cards.length === 1 && g.cards[0].w >= 3} role="group" aria-labelledby="{uid}-{i}" data-lane={g.id}>
      <div class="lane-h" id="{uid}-{i}" aria-hidden="true">
        {#if byStatus}{#if g.id === 'term'}<Icon name="terminal" size="s" />{:else}<span class="dot {LANE_DOT[g.id as Lane]}"></span>{/if}
        {:else if p?.kind === 'host'}<span class="lane-glyph" title={t('panel.hostHint', { addr: p.addr ?? '' })}><Icon name="server" size="s" /></span>
        {:else}<span class="dot {wsDot(p)}"></span>{/if}
        <span class="lane-name">{byStatus ? t(`cv.lane.${g.id}`) : g.id}</span>
        {#if word}<span class="lane-st">{word}</span>{/if}
        {#if p?.status === 'running' && !p.reachable}<span class="badge warn" title={t('agents.noAgentd')}>agentd</span>{/if}
        <span class="lane-n">· {g.cards.length}</span>
      </div>
      <div class="canvas c{ui.cols} lane-grid" role="list" data-lane-grid={g.id}></div>
    </div>
  {/each}
  <!-- where a card is made: it stands here only until `place` moves it into its group, never drawn there — not in the accessibility
       tree either (the span keeps the `{#each}` from being the only child, whose fast clearing would leave the cards that stand in the
       groups) -->
  <div class="canvas c{ui.cols} lane-grid lane-pool" role="presentation" bind:this={pool}>{#each made as c (key(c))}<Card card={c} board />{/each}<span hidden></span></div>
  {#if !ui.cards.length}<div class="empty"><span class="ic"><Icon name="grid" size="l" /></span><b>{t('canvas.empty')}</b><span>{t('canvas.emptyHint')}</span></div>{/if}
</div>

<style>
  /* the groups stand in the columns of the canvas (app.css `.boards`); a group is its heading and the grid of the canvas under it */
  .lane { display: flex; flex-direction: column; gap: 10px; min-width: 0; }
  .lane-h { display: flex; align-items: center; gap: 8px; min-height: 24px; font-size: 12.5px; font-weight: 600; color: var(--fg-2); }
  .lane-name { min-width: 0; overflow-wrap: anywhere; color: var(--fg-1); }
  .lane-st, .lane-n { color: var(--fg-3); font-weight: 400; }
  .lane-glyph { display: inline-flex; color: var(--fg-3); }
  /* where a card is made: a grid of no height while it is empty, never `display: none` — a card moved through a box that is not drawn
     loses the scroll of its feed, `moveBefore` or not (measured in Chromium: two moves in a row through a hidden box take the feed
     from 140 px to 0, through a drawn one they keep it) */
  .lane-pool { min-height: 0; }
  .boards:global(.drop-target) { outline: 2px dashed rgb(var(--accent-rgb) / .5); outline-offset: 4px; border-radius: var(--r-3); }
</style>
