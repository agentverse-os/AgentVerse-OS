<!-- The queue's own line over the messages that wait: how many there are and what they wait for — the turn that runs; the owner's word, after his stop; the usage
     limit that cut the turn: until when, they go by themselves then. Where they wait for him or for the limit — what he can do of it: send them, throw them away,
     take the chat to another account, which sends them too. Its styles are `.qhead` of subagents.css. -->
<script lang="ts">
  import { accountMenu, accountsFor, data, whenWords } from './state.svelte';
  import { menu } from './menu.svelte';
  import { t } from './i18n';
  import Icon from './Icon.svelte';
  let { project, id, agent, n, paused, until, onclear, onresume }: { project: string; id: string; agent: string; n: number; paused: boolean; /** seconds */ until: number | null; onclear: () => void; onresume: () => void } = $props();
  const kind = $derived(paused ? 'paused' : until ? 'limit' : 'going');
  const says = $derived(paused ? t('qu.paused', { n }) : until ? whenWords('qu.limit', until, { n }) : n === 1 ? t('qu.head.x1') : t('qu.head.n', { n }));
  /** another account of the engine's: pi and Oh My Pi have none, and on a server of the owner's own none is placed */
  const elsewhere = $derived(kind === 'limit' && data.project(project)?.kind !== 'host' && accountsFor(agent).length > 0);
  const accounts = (el: HTMLElement) => menu.show(el, accountMenu({ project, kind: 'session', id }).filter(i => !i.sep));
</script>

<div class="qhead" class:limit={kind === 'limit'} data-queue-head={kind}>
  <Icon name={kind === 'paused' ? 'pause' : kind === 'limit' ? 'clock' : 'layers'} size="s" /><span class="ell" title={says}>{says}</span><span class="sp"></span>
  {#if kind !== 'going'}<span class="acts">{#if elsewhere}<button class="ghost xs" data-queue-account onclick={(e) => { e.stopPropagation(); accounts(e.currentTarget); }}>{t('qu.account')}</button>{/if}<button class="ghost xs" data-queue-clear onclick={onclear}>{t('qu.clear')}</button><button class="ghost xs go" data-queue-resume title={t('qu.resumeHint')} onclick={onresume}>{t('qu.resume')}</button></span>{/if}
</div>
