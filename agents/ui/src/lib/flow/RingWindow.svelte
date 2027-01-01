<!-- "An arrow back is a circle": what a press on the pill of an arrow back opens on the canvas, and on its line in the strip and in the list. A small window like
     those of "⋯" (FlowWindows.svelte): on a phone a sheet from below; Escape, a press outside and the browser's Back close it. The arrow is known by its ends: one
     another device has taken away closes the window. -->
<script lang="ts">
  import '../mcpskills.css';
  import { untrack } from 'svelte';
  import { t } from '../i18n';
  import MsWindow from '../ui/MsWindow.svelte';
  import { keyOf } from './graph';
  import { nav } from './nav.svelte';
  import type { OpenFlow } from './open.svelte';
  import { backTo } from './say';
  import RingForm from './RingForm.svelte';
  let { f, arrow, onclose }: { f: OpenFlow; arrow: string; onclose: () => void } = $props();
  const a = $derived(f.drawn?.arrows.find((x) => keyOf(x) === arrow && x.max !== undefined) ?? null);
  $effect(() => { if (!a) untrack(onclose); });
  $effect(() => { nav.over = onclose; return () => { if (nav.over === onclose) nav.over = null; }; });
</script>

{#if a}
  <MsWindow label={t('fl.ring.title')} cls="small" {onclose}>
    <div class="ms-db fl-ring-w" data-flow-window="ring"><h2>{t('fl.ring.title')}</h2><p class="muted sm">{backTo(f.drawn, a)}</p><RingForm {f} {a} oncut={onclose} /></div>
    <footer class="ms-df"><span class="sp"></span><button onclick={onclose}>{t('common.close')}</button></footer>
  </MsWindow>
{/if}

<style>
  .fl-ring-w { gap: 12px !important; } .fl-ring-w > p { margin: -8px 0 0; overflow-wrap: anywhere; }
</style>
