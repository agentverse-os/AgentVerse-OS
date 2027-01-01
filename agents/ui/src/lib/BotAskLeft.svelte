<!-- The owner's own words for a bot's question that went while they were typed: answered on another device, the task
     closed. They were not sent, and they stay to be seen — whatever the owner typed is his, and a question that goes does
     not take it away silently — until he puts them away. The same in the card of the task and in "Inbox" (botAsk.svelte.ts
     keeps them by the task). -->
<script lang="ts">
  import { pendingOf, dropText } from './botAsk.svelte';
  import { t } from './i18n';
  let { bot, n }: { bot: string; n: number } = $props();
  const p = $derived(pendingOf(bot, n));
</script>

{#if p.text.trim()}
  <div class="bl" data-ask-unsent={n}>
    <p class="bl-w">{t('ask.unsent')}</p>
    <p class="bl-t" data-ask-unsent-text>{p.text}</p>
    <button type="button" class="xs ghost" data-ask-unsent-drop onclick={() => dropText(bot, n)}>{t('ask.unsentDrop')}</button>
  </div>
{/if}

<style>
  .bl { display: flex; flex-direction: column; align-items: flex-start; gap: 5px; min-width: 0; padding: 7px 10px; border: 1px dashed var(--line-3); border-radius: var(--r-2); background: var(--bg-2); }
  .bl-w { margin: 0; font-size: 12px; line-height: 1.45; color: var(--fg-2); overflow-wrap: anywhere; }
  /* the owner's words as he typed them: his lines, any length, a long word wraps */
  @media (any-pointer: coarse), (max-width: 599px) { .bl button { min-height: 44px; } }
  .bl-t { margin: 0; align-self: stretch; padding-left: 8px; border-left: 2px solid var(--line-2); font-size: 12.5px; line-height: 1.5; color: var(--fg-1); white-space: pre-wrap; overflow-wrap: anywhere; user-select: text; }
</style>
