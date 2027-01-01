<!-- How many answers of a chat, of a bot, of a room the owner has not seen (readMarks.svelte.ts): the one look of that number in every list — in the accent colour, where the dot of a chat at rest stands otherwise. -->
<script lang="ts">
  import { tn } from './i18n';
  import './readmarks.css';
  let { n }: { n: number } = $props();
</script>

<span class="unseen num" data-unseen={n} title={tn('rd.n', n)}><span aria-hidden="true">{n > 99 ? '99+' : n}</span><span class="vh">{tn('rd.n', n)}</span></span>
