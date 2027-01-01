<!-- What stands for a step before its name: the icon of its kind, and of a step that is a bot his own face. -->
<script lang="ts">
  import BotAvatar from '../BotAvatar.svelte';
  import Icon from '../Icon.svelte';
  import type { Step } from './graph';
  import { botIn, iconOf } from './say';
  let { s, ws = '', size = 's', px = 20 }: { s: Step; ws?: string; size?: 's' | 'm'; /** how large a face is */ px?: number } = $props();
  const b = $derived(s.kind === 'bot' ? botIn(s, ws) : null);
</script>

{#if b}<BotAvatar avatar={b.avatar} size={px} />{:else}<Icon name={iconOf(s)} {size} />{/if}
