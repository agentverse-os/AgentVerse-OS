<!-- A folding block of the bot panel: the chevron and the title as the folded "model, effort…" of BotForm.svelte and the
     price families of "Settings" have them, a one-line summary after a dot, whatever the block puts on the right of its
     header (a switch, a button), its body below. A button, not <details>: a switch in the header must not fold the block. -->
<script lang="ts">
  import type { Snippet } from 'svelte';
  import Icon from './Icon.svelte';
  let { title, summary = '', open = $bindable(false), blk, off = false, head, children }: { title: string; summary?: string; open?: boolean; blk: string; off?: boolean; head?: Snippet; children: Snippet } = $props();
  const uid = $props.id();
</script>

<section class="bfold" class:open class:off data-blk={blk}>
  <div class="bf-head">
    <button type="button" class="bf-toggle" aria-expanded={open} aria-controls="{uid}-b" onclick={() => (open = !open)}><Icon name="chevD" size="s" /><b>{title}</b>{#if summary}<span class="bf-sum">· {summary}</span>{/if}</button>
    {#if head}<span class="bf-right">{@render head()}</span>{/if}
  </div>
  {#if open}<div class="bf-body" id="{uid}-b">{@render children()}</div>{/if}
</section>

<style>
  .bfold { border-top: 1px solid var(--line-1); padding-top: 8px; min-width: 0; display: flex; flex-direction: column; gap: 8px; }
  .bf-head { display: flex; align-items: center; gap: 8px; min-width: 0; }
  /* the header reads as one sentence: the chevron, the title, the summary after a dot, wrapping as text does */
  .bf-toggle { display: block; flex: 1 1 auto; min-width: 0; height: auto; min-height: 26px; padding: 4px 0; border: 0; background: transparent; color: var(--fg-2); font-size: 12.5px; line-height: 1.45; text-align: left; white-space: normal; cursor: pointer; }
  .bf-toggle :global(svg) { display: inline-block; vertical-align: -2px; margin-right: 6px; transform: rotate(-90deg); transition: transform var(--dur); color: var(--fg-3); }
  .open > .bf-head .bf-toggle :global(svg) { transform: none; }
  .bf-toggle b { font-weight: 600; color: var(--fg-1); }
  .bf-sum { color: var(--fg-3); margin-left: 5px; overflow-wrap: anywhere; }
  .bf-right { flex: none; display: inline-flex; align-items: center; gap: 6px; }
  .bf-body { display: flex; flex-direction: column; gap: 8px; min-width: 0; }
  .off > .bf-body { opacity: .62; }
  @media (pointer: coarse) { .bf-toggle { min-height: 44px; padding: 11px 0; font-size: 13.5px; } }
</style>
