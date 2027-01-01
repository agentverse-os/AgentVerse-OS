<!-- What a run says of a step on one line: the mark of its state, the answer of a condition, the time and the money. On a card of the strip and in a row of the list. -->
<script lang="ts">
  import Icon from '../Icon.svelte';
  import { t } from '../i18n';
  import type { Look } from './say';
  let { look, wrap = false, way = '' }: { look: Look; /** the words take a second line: a row grows, a card does not */ wrap?: boolean; /** the answer of a condition, when `look` says it in words: its colour is that of its way */ way?: Look['exit'] } = $props();
  const words = $derived([look.exit ? t(`fl.sp.${look.exit}`) : '', look.line].filter(Boolean).join(' · '));
</script>

<span class="fl-s" class:fl-wrap={wrap} data-tone={look.tone} data-way={way || undefined}>{#if look.mark === 'spin'}<i class="fl-spin"></i>{:else if look.mark === 'wait'}<i class="dot waiting"></i>{:else if look.mark}<Icon name={look.mark} size="s" />{/if}<span class="fl-st">{words}</span></span>

<style>
  .fl-s { display: flex; align-items: center; gap: 5px; min-width: 0; font-size: 12.5px; line-height: 17px; color: var(--fg-3); font-variant-numeric: tabular-nums; } .fl-s > :global(svg) { flex: none; } .fl-s > .dot { margin: 0 1px 0 3px; }
  .fl-s[data-tone="work"] { color: var(--accent-text); } .fl-s:is([data-tone="wait"], [data-tone="pause"]) { color: var(--warn-text); } .fl-s[data-tone="done"] { color: var(--ok-text); } .fl-s:is([data-tone="fail"], [data-way="no"]) { color: var(--bad-text); }
  .fl-st { min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; } .fl-wrap { align-items: flex-start; } .fl-wrap > :global(svg) { margin-top: 1.5px; } .fl-wrap > :is(.dot, .fl-spin) { margin-top: 4px; } .fl-wrap > .fl-spin { margin-top: 2.5px; } .fl-wrap > .fl-st { white-space: normal; overflow-wrap: anywhere; }
</style>
