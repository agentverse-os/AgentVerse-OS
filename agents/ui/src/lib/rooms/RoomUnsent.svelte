<!-- What the owner has written that is not in the feed of the service yet: the message, pale, and under it what becomes of it and what can be done. One with files
     has them in it, and under it how much of them is on the host: they go first, piece by piece, and may be taken back until the last one. Where there is no room
     for them it is said what would make it. What was taken back stands in its place for a while. -->
<script lang="ts">
  import { t } from '../i18n';
  import { toast } from '../toast.svelte';
  import FileChips from '../FileChips.svelte';
  import { onProgress } from '../uploads';
  import { copyText } from './copy';
  import { askFree, roomFor, sizeWords } from './files';
  import type { OpenRoom, Unsent } from './open.svelte';
  let { r, u }: { r: OpenRoom; u: Unsent } = $props();
  /** …as their sender says between two readings of the outbox */
  let told = $state.raw<Record<string, number>>({}), asks = $state(false);
  $effect(() => onProgress((file, have) => { if (u.files.some((f) => f.file === file)) told = { ...told, [file]: have }; }));
  const all = $derived(u.files.reduce((n, f) => n + f.size, 0)), have = $derived(u.files.reduce((n, f) => n + Math.min(f.size, told[f.file] ?? f.have), 0)), n = $derived(all ? Math.floor((have / all) * 100) : 0);
  const no = $derived(u.state === 'refused' && u.why === 'full' ? u.no : null), room = $derived(no ? roomFor(no, all - have) : null);
  const words = $derived(u.state === 'refused' ? t('rm.u.refused', { why: no ? t(no.of === 'disk' ? 'rm.fl.disk' : 'rm.fl.cap') : u.words }) : u.behind && u.state === 'sending' ? t('rm.fl.behind') : all ? t(u.state === 'offline' ? 'rm.fl.offline' : 'rm.fl.sending', { n }) : t(u.state === 'offline' ? 'rm.u.offline' : 'rm.u.sending'));
  // (the lines whose files went say so when they are read again)
  async function free(days: Parameters<typeof askFree>[0]) { if (asks) return; asks = true; try { if (await askFree(days)) void r.read(); } finally { asks = false; } }
</script>

<div class="rl-me pale" class:no={u.state === 'refused'} data-unsent={u.state} data-rid={u.rid}>{#if u.pictures.length}<div class="rl-pics">{#each u.pictures as src, i (i)}<img {src} alt={t('rm.picture', { n: i + 1 })} />{/each}</div>{/if}{#if u.files.length}<FileChips files={u.files.map((f) => ({ ...f, gone: false }))} />{/if}{u.text}</div>
{#if u.state === 'dropped'}
  <!-- (the word stands where the button was, as wide as that: the second press of a hurried finger lands on it) -->
  <div class="rl-way"><button class="sm ghost" data-bring onclick={() => r.bring(u.rid)}>{t('rm.u.bring')}</button><span class="rl-was" role="status"><i aria-hidden="true">{t('rm.u.drop')}</i><span>{t('rm.u.dropped')}</span></span></div>
{:else}<div class="rl-way" class:no={u.state === 'refused'} class:files={all > 0} role={all && u.state === 'sending' ? undefined : 'status'}>
  {#if all && u.state !== 'refused' && !(u.behind && u.state === 'sending')}<span class="rl-bar" role="progressbar" aria-label={words} aria-valuemin="0" aria-valuemax="100" aria-valuenow={n}><i style="width: {n}%"></i></span>{/if}<span>{words}</span>
  {#if u.state === 'refused'}
    {#if room && 'term' in room}<button class="sm" data-free={room.term} onclick={() => void free(room.term)}>{t('rm.fl.free', { size: sizeWords(room.bytes) })}</button>
    {:else}
      {#if room}<span class="more">{t('rm.fl.noOld', { room: room.room, size: sizeWords(room.bytes) })}</span>{/if}
      {#if u.why === 'empty' || u.why === 'workspace_gone'}<button class="sm" onclick={() => void copyText(u.text).then(() => toast(t('md.copied')))}>{t('md.copy')}</button>{:else}<button class="sm" onclick={() => r.again(u.rid)}>{t('rm.u.again')}</button>{/if}
    {/if}
  {/if}
  {#if u.state !== 'sending' || have < all || u.behind}<button class="sm ghost" data-drop onclick={() => r.drop(u.rid)}>{t('rm.u.drop')}</button>{/if}
  {#if u.alone && all && u.state !== 'refused'}<span class="more">{t('rm.fl.alone')}</span>{/if}
</div>{/if}
