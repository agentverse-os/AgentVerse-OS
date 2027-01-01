<!-- The files of a line of a room, wherever they stand — under a message of the owner's, an answer, a note, a message on its way (`RoomFile`): a picture is drawn in
     its place, a press opens it whole; a file of any other kind is a chip with its name and size, a press downloads it: nothing but a picture is ever opened here.
     One that was deleted keeps its name and says so. And the files of a message in a chat of a workspace (SentFiles.svelte): there `take` brings the file, for it
     lies where the agent works. -->
<script lang="ts">
  import Icon from './Icon.svelte';
  import { t } from './i18n';
  import { hurried, iconOf, local, sizeWords } from './fileLook';
  import type { RoomFile } from './roomsLite';
  import { data } from './state.svelte';
  import './filechips.css';
  let { files, href, take }: { files: RoomFile[]; /** where the bytes are; none — on this device alone */ href?: (f: RoomFile) => string; /** a press, where the file is asked of first: true — it is gone */ take?: (f: RoomFile) => Promise<boolean> } = $props();
  /** deleted on another device since the line was read: found out by the press, of a picture — when it does not come */
  let lost = $state.raw<ReadonlySet<string>>(new Set());
  const gone = (f: RoomFile) => f.gone || lost.has(f.file), pictures = $derived(files.filter((f) => f.shown !== false && !gone(f))), others = $derived(take || data.knows('room_files') === true ? files.filter((f) => f.shown === false || gone(f)) : []);
  // (the download goes its own way; beside it the service is asked whether the file is there: the browser says only that it did not come)
  async function look(f: RoomFile) { try { const r = await fetch(href!(f), { method: 'HEAD', cache: 'no-store' }); if (r.status === 404) lost = new Set([...lost, f.file]); } catch { /* no network: the browser says so */ } }
  let going = $state('');
  async function press(e: Event, f: RoomFile) { if (!take) { if (hurried(f.file)) e.preventDefault(); void look(f); return; } e.preventDefault(); if (going === f.file) return; going = f.file; try { if (await take(f)) lost = new Set([...lost, f.file]); } finally { if (going === f.file) going = ''; } }
</script>

<!-- (no blank between the two boxes: in a message of the owner's, whose blanks and lines are kept, it would be a line) -->
{#snippet chip(f: RoomFile)}<i><Icon name={iconOf(f)} size="s" /></i><span><b>{f.name || t('rm.picture', { n: files.indexOf(f) + 1 })}</b><small>{gone(f) ? t('rm.fl.gone') : sizeWords(f.size)}</small></span>{/snippet}

{#if pictures.length}<div class="rl-pics">{#each pictures as f, i (`${i}:${f.file}`)}{#if href}<a href={href(f)} target="_blank" rel="noopener"><img src={href(f)} alt={f.name || t('rm.picture', { n: i + 1 })} loading="lazy" decoding="async" onerror={() => void look(f)} /></a>{:else}<img use:local={f.file} alt={f.name || t('rm.picture', { n: i + 1 })} />{/if}{/each}</div>{/if}{#if others.length}<div class="rl-files">{#each others as f, i (`${i}:${f.file}`)}{#if href && !gone(f)}<a class="rl-file" href={href(f)} download={f.name} title={t('af.get', { name: f.name })} aria-label={t('af.get', { name: f.name })} data-file={f.file} aria-busy={going === f.file || undefined} onclick={(e) => void press(e, f)}>{@render chip(f)}{#if going === f.file}<span class="cf-spin"></span>{:else}<Icon name="download" size="s" />{/if}</a>{:else}<span class="rl-file" class:gone={gone(f)} data-file={f.file}>{@render chip(f)}</span>{/if}{/each}</div>{/if}
