<!-- What stands over the page of a phone, and under or beside the strip of an unfolded Fold: a bar and what it holds — the settings of a step, what a step did, the
     runs. `split` as in FlowPhone.svelte: '' — a page of its own that comes from the right, its bar leads back; else a part of the page with "×". Escape closes it,
     unless a menu or the model picker stands over it: those hear the key first. -->
<script lang="ts">
  import { onMount, type Snippet } from 'svelte';
  import { cubicOut } from 'svelte/easing';
  import Icon from '../Icon.svelte';
  import { t } from '../i18n';
  import { menu } from '../menu.svelte';
  import { modelPicker } from '../modelPicker.svelte';
  import { inSight } from '../fold.svelte';
  let { split, icon = '', title, undo, first = false, onclose, children }: {
    split: '' | 'below' | 'beside'; icon?: string; title: string; /** "Undo" in its bar */ undo?: { can: boolean; run: () => void }; /** the keyboard goes to its first field */ first?: boolean;
    onclose: () => void; children: Snippet;
  } = $props();
  let box = $state<HTMLElement | null>(null), body = $state<HTMLElement | null>(null);
  const mm = (q: string) => typeof matchMedia === 'function' && matchMedia(q).matches;
  const slide = (_: Element) => ({ duration: split || mm('(prefers-reduced-motion: reduce)') ? 0 : 200, easing: cubicOut, css: (k: number) => `transform: translateX(${(1 - k) * 100}%)` });
  onMount(() => {
    // (a page takes the focus of what opened it. Under a finger no field does: the keyboard would cover half of the page by itself)
    if (!split) requestAnimationFrame(() => { if (!box || box.contains(document.activeElement)) return; const field = first && !mm('(pointer: coarse)') ? body?.querySelector<HTMLElement>('textarea, input, select') : null; (field ?? box).focus({ preventScroll: true }); });
    // the phone's keyboard came up: the field typed in stays in sight above it
    let was = 0; const ro = new ResizeObserver(() => { const h = body?.clientHeight ?? 0, a = document.activeElement; if (h < was && a instanceof HTMLElement && body?.contains(a) && a.matches('input, textarea')) inSight(a); was = h; }); if (body) ro.observe(body);
    return () => ro.disconnect();
  });
  function keys(e: KeyboardEvent) { if (e.key !== 'Escape' || menu.open || modelPicker.owner || e.defaultPrevented) return; e.preventDefault(); e.stopPropagation(); onclose(); }
</script>

<!-- svelte-ignore a11y_no_noninteractive_element_interactions -->
<section class="fl-over" class:page={!split} bind:this={box} tabindex="-1" aria-label={title} data-flow-over={split || 'page'} onkeydown={keys} in:slide out:slide>
  <div class="top fl-over-top">
    {#if !split}<button class="icon ghost" aria-label={t('fl.up')} title={t('fl.up')} data-flow-back onclick={onclose}><Icon name="chevronLeft" /></button>{/if}
    {#if icon}<span class="fl-over-i"><Icon name={icon} size={split ? 's' : 'm'} /></span>{/if}
    <h2 class="ell" title={title}>{title}</h2><span class="sp"></span>
    {#if undo}<button class="icon ghost" aria-label={t('fl.undo')} title={t('fl.undo')} data-flow-undo disabled={!undo.can} onclick={undo.run}><Icon name="undo" /></button>{/if}
    {#if split}<button class="icon ghost" aria-label={t('common.close')} title={t('common.close')} data-flow-close onclick={onclose}><Icon name="x" /></button>{/if}
  </div>
  <!-- (`data-following`: read from its beginning — Md.svelte takes a box at its end for a chat that follows its last message) -->
  <div class="fl-over-body" data-following="false" bind:this={body}>{@render children()}</div>
</section>

<style>
  .fl-over { min-width: 0; min-height: 0; display: flex; flex-direction: column; background: var(--bg-1); outline: none; }
  .fl-over.page { position: absolute; inset: 0; z-index: 20; background: var(--bg-0); }
  .fl-over-top > button { flex: none; } .fl-over-top h2 { font-size: 15px; font-weight: 600; min-width: 0; } .fl-over-i { flex: none; display: inline-flex; color: var(--fg-2); }
  .fl-over-body { flex: 1; min-height: 0; overflow: hidden auto; overscroll-behavior: contain; padding: 12px 12px 20px; }
  @media (max-width: 599px) { .fl-over-top { gap: 6px; } }
  /* (as the part of the page under the canvas: FlowBoard.svelte) */
  .fl-over:not(.page) .fl-over-top { height: 44px; padding: 0 6px 0 14px; background: transparent; } .fl-over:not(.page) h2 { font-size: 13.5px; } .fl-over:not(.page) .fl-over-i { color: var(--fg-3); } .fl-over:not(.page) .fl-over-body { padding: 14px; }
</style>
