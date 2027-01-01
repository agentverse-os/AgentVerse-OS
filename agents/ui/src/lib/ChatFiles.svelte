<!-- The files in the field of a chat, as they stand in the field of a room (rooms/RoomComposer.svelte): icon, name, size, "×"; one that cannot go in red, with its
     reason, before the others. They go to the host as soon as they are chosen, and each says how much of it is there. Under them stands what the message waits for,
     once "Send" was pressed: it can be called back. What makes room where the host has none is offered as in a room. -->
<script lang="ts">
  import { tick } from 'svelte';
  import Icon from './Icon.svelte';
  import { anew, callBack, detach, downOf, farOf, freeOld, net } from './chatFiles.svelte';
  import type { Draft, FieldFile } from './codeDrafts.svelte';
  import { iconOf, leaves, sizeWords } from './fileLook';
  import { t } from './i18n';
  import { roomFor } from './roomsLite';
  import { unfold } from './unfold';
  import { actions, data } from './state.svelte';
  import './filechips.css';
  let { d, at, ws }: { d: Draft; /** the key of the draft */ at: string; ws: string } = $props();
  const files = $derived(d.files), waits = $derived(d.waits), far = $derived(farOf(files));
  // (what the workspace does is told by the tree as soon as it changes, not by the next try of the message)
  const how = $derived(!waits ? '' : waits.how === 'files' && net.lost ? 'offline' : /^(?:stands|starts|silent)$/.test(waits.how) ? downOf(ws) || waits.how : waits.how);
  const stands = $derived(how === 'stands' || (how === 'silent' && data.project(ws)?.kind !== 'host'));
  const BAD = { empty: 'rm.fl.empty', folder: 'rm.fl.folder', gone: 'rm.fl.lost' };
  /** what stands under its name: why it cannot go, how much of it is on the host, or its size alone */
  function says(f: FieldFile): string {
    if (f.bad) return f.bad === 'big' ? t('rm.fl.big', { size: sizeWords(f.size, true) }) : f.bad === 'gone' && f.path ? t('cf.gone') : t(BAD[f.bad]); const size = sizeWords(f.size);
    return f.path || f.have >= f.size ? size : net.lost ? t('cf.farOffline', { size }) : t('cf.far', { size, n: Math.floor((f.have / f.size) * 100) });
  }
  // (there may be more of them than are seen: what was added last is in sight, or what does not fit)
  let shelf = $state<HTMLElement | null>(null), had = 0; $effect(() => { const n = files.length; if (n > had) void tick().then(() => (shelf?.querySelector('.rc-file.no') ?? shelf?.lastElementChild)?.scrollIntoView({ block: 'nearest' })); had = n; });
  // (one that is taken away keeps its place for a moment: what moves into it would get the second press of a hurried finger)
  let taken = ''; const isTaken = (file: string) => () => taken === file;
  /** the host has not taken one of them: why, and what would make room */
  const no = $derived(files.find((f) => f.no)?.no ?? null), room = $derived(no?.room ? roomFor(no.room, files.reduce((n, f) => n + (f.no ? f.size - f.have : 0), 0)) : null);
  const upper = (s: string) => s.slice(0, 1).toLocaleUpperCase() + s.slice(1), noWords = $derived(!no ? '' : room && 'room' in room ? `${no.words.replace(/\.$/, '')}. ${upper(t('rm.fl.noOld', { room: room.room, size: sizeWords(room.bytes) }))}` : no.words);
  let asks = $state(false);
  async function free() { if (asks || !room || !('term' in room)) return; asks = true; try { await freeOld(room.term); } finally { asks = false; } }
</script>

{#if files.length}<div class="cf-field" class:tight={!!waits || d.images.length > 0} role="group" aria-label={t('cf.files')} bind:this={shelf} data-chat-files={files.length}>
  {#each files as f (f.file)}<span class="rc-file" class:no={!!f.bad} data-file={f.file} data-bad={f.bad || undefined} out:leaves|global={isTaken(f.file)}><i><Icon name={iconOf(f)} size="s" /></i><span><b dir="auto">{f.name}</b><small>{says(f)}</small></span>{#if waits}<span></span>{:else}<button type="button" class="x" onclick={() => { taken = f.file; detach(at, f.file); }} aria-label={t('cmp.removeAttachment', { name: f.name })} title={t('cmp.removeAttachment', { name: f.name })}>×</button>{/if}{#if !f.bad && !f.path && f.have < f.size}<span class="cf-far" class:still={net.lost || !!f.no} role="progressbar" aria-label={f.name} aria-valuemin="0" aria-valuemax="100" aria-valuenow={Math.floor((f.have / f.size) * 100)}><i style="width: {(f.have / f.size) * 100}%"></i></span>{/if}</span>{/each}
</div>{/if}
{#if no}<div class="composer-error cf-no" role="alert" data-files-no><span title={noWords} use:unfold={noWords}>{noWords}</span>{#if room && 'term' in room}<button type="button" class="xs" data-files-free={room.term} disabled={asks} onclick={() => void free()}>{t('rm.fl.free', { size: sizeWords(room.bytes) })}</button>{:else}<button type="button" class="xs" data-files-anew onclick={() => anew(at)}>{t('cf.freed')}</button>{/if}</div>{/if}
<!-- (a region that is always there: a screen reader says its words as they change — but not how far the files are: that would never end) -->
<div class="live-slot" role="status" data-files-wait={how || undefined}>{#if waits}<div class="composer-notice cf-wait" class:stands={stands || how === 'starts' || how === 'silent'}><Icon name={how === 'offline' ? 'cloudoff' : how === 'stands' || how === 'silent' ? 'moon' : 'clip'} size="s" /><span>{#if waits.text.trim()}<b class="cf-said" dir="auto" data-files-words>{waits.text}</b>{/if}{t(`cf.w.${how}`)}{#if far < 100}<span aria-hidden="true">{` · ${far}\u00a0%`}</span>{/if}</span>{#if how !== 'going'}<span class="cf-acts">{#if stands}<button type="button" class="xs" data-files-start onclick={() => void actions.startWorkspace(ws)}>{t('panel.start')}</button>{/if}<button type="button" class="xs ghost" data-files-back onclick={() => callBack(at)}>{t('cf.back')}</button></span>{/if}</div>{/if}</div>
