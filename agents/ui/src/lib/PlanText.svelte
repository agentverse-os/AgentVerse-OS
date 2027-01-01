<!-- The plan of a request (`planOf`): the whole of it over the buttons that answer it, in the card of the chat and in "Inbox" alike — approved, it is what
     the agent will do. Nothing of it is left out: what Markdown would hide is drawn as it is written (`literal`). It scrolls in itself, so that "Allow"
     stays near it, and opens at its beginning: Md keeps a box that is nearly at its end there, as a chat, unless the box says it follows nothing
     (`data-following`). -->
<script lang="ts">
  import Md from './Md.svelte';
  let { text }: { text: string } = $props();
</script>

<div class="plan-text" data-plan data-following="false"><Md {text} literal /></div>

<style>
  .plan-text { min-width: 0; max-height: min(360px, 50vh); max-height: min(360px, 50dvh); overflow: auto; padding: 8px 10px; background: var(--bg-4); border: 1px solid var(--line-1); border-radius: var(--r-1); font-size: 13px; overflow-wrap: anywhere; }
  /* What is past the edge of a phone is as good as left out. A command is read to its end, as in the card of a request to run one; other code scrolls sideways,
     as in a message — a drawing would come apart. The cells of a table wrap: the app's keep one line, and the last columns — the risk, the way back — are out
     of sight. */
  .plan-text :global(pre code:is(.language-sh, .language-bash, .language-shell, .language-zsh, .language-console, .language-sql)) { white-space: pre-wrap; }
  .plan-text :global(:is(th, td)) { white-space: normal; overflow-wrap: break-word; }
</style>
