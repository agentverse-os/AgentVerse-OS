<script lang="ts">
  // The switch of the canvas's arrangements: "By status · By workspace · Manual" in the top bar of "Code", next to the choice of columns (Work.svelte). "Manual" is
  // the canvas as it was; the device keeps the choice (`ui.canvasBy`, `agents.ui`). Where the bar has no room for three buttons, one names the arrangement and opens
  // the choice, the chosen one ticked (`lay-pick`, its glyph given up for the name); narrower still, it keeps the glyph and says the arrangement in its label. On a
  // phone (`row`) the three stand in a row over the cards: its bar had no room even for the one button (measured: the bar of a 390-pixel phone needs 391 px with it
  // — Russian, "By status" —, a 280-pixel one 316 with its glyph alone).
  import { ui } from '../state.svelte';
  import { CANVAS_BYS, type CanvasBy } from '../canvasBoards';
  import { menu } from '../menu.svelte';
  import { t } from '../i18n';
  import Icon from '../Icon.svelte';
  let { row = false }: { row?: boolean } = $props();
  const word = (b: CanvasBy) => t(`cv.by.${b}`);
  function choose(el: HTMLElement) {
    menu.show(el, [{ header: true, label: t('cv.by') }, ...CANVAS_BYS.map(b => ({ label: word(b), checked: ui.canvasBy === b, on: () => (ui.canvasBy = b) }))]);
  }
</script>

{#if row}
  <div class="filters lay-row" role="group" aria-label={t('cv.by')}>{#each CANVAS_BYS as b (b)}<button class:active={ui.canvasBy === b} aria-pressed={ui.canvasBy === b} data-by={b} onclick={() => (ui.canvasBy = b)}>{word(b)}</button>{/each}</div>
{:else}
  <span class="seg lay-seg" role="group" aria-label={t('cv.by')}>{#each CANVAS_BYS as b (b)}<button class:active={ui.canvasBy === b} aria-pressed={ui.canvasBy === b} data-by={b} onclick={() => (ui.canvasBy = b)}>{word(b)}</button>{/each}</span>
  <button class="sm ghost lay-pick" aria-haspopup="menu" aria-label={t('cv.pick', { by: word(ui.canvasBy) })} title={t('cv.by')} onclick={(e) => { e.stopPropagation(); choose(e.currentTarget as HTMLElement); }}><span class="lay-ic"><Icon name="layers" size="s" /></span><span class="lay-name">{word(ui.canvasBy)}</span><Icon name="chevD" size="s" /></button>
{/if}

<style>
  .lay-seg { flex: none; }
  .lay-pick { display: none; flex: none; gap: 4px; padding: 0 8px; }
  .lay-name { white-space: nowrap; }
  .lay-ic { display: none; }
  .lay-row { flex-shrink: 0; margin-bottom: 8px; }
  /* the words of the row as big as those of the bar's switches (`.seg`): the `.filters` of the tree are 11.5 px */
  .lay-row button { font-size: 12.5px; }
  /* The thresholds are the widths the bar's content needs (the container's content box), measured on the build of this part in the
     four languages (Ukrainian the widest for the three buttons, English "By workspace" for the one): with a mouse the three buttons
     and "⋯" of the columns need 518 px, the one button with its name 365; under a finger, where every button is 44 px, 550 and 397
     (Surface Duo with the tree and the inspector has 410). The word "columns" and then the choice of columns give way first
     (Work.svelte); a few pixels to spare. On the app's font (Inter, measured — the narrowest width where nothing is cut): three
     buttons and "⋯" 502.5 px with a mouse, 554.75 under a finger; the one button 347.75 and 399.5. */
  @container worktop (max-width: 527.98px) { .lay-seg { display: none; } .lay-pick { display: inline-flex; } }
  @container worktop (max-width: 373.98px) { .lay-name { display: none; } .lay-ic { display: inline-flex; } }
  @media (pointer: coarse) {
    @container worktop (max-width: 559.98px) { .lay-seg { display: none; } .lay-pick { display: inline-flex; } }
    @container worktop (max-width: 405.98px) { .lay-name { display: none; } .lay-ic { display: inline-flex; } }
  }
  /* A narrow screen split by an upright fold (a foldable phone held as a book, 690 px): the three buttons, at the right of the bar,
     reach over the hinge (measured: "By status" in the zone of the fold) — there the arrangement is one button, right of it. Not a
     rule of the fold for the app: this switch only, so that it puts nothing new on the hinge. */
  @media (horizontal-viewport-segments: 2) and (max-width: 859px) { .lay-seg { display: none; } .lay-pick { display: inline-flex; } }
</style>
