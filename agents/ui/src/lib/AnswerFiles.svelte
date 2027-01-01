<!-- The files an answer hands over, under it: the tiles of the rooms (FileChips.svelte), kept apart until the two are one. A press downloads at once; "⋯" — what a
     press on the name in the words does. A picture is seen over its tile, and opens whole by a press, as in the rooms. Four of them, the rest behind "N more". Two
     files of one name say their folders. A file over 64 MB cannot be given out of here and leads to "Files"; one that is gone keeps its name and says so. -->
<script lang="ts">
  import Icon from './Icon.svelte';
  import { api } from './api';
  import { shownName } from './answerFiles';
  import { iconOf, MAX_FILE, sizeWords, type Tile } from './answerLook.svelte';
  import { t } from './i18n';
  let { files, ws, show, take, menu, el = $bindable(null) }: { files: Tile[]; ws: string; show?: (path: string, dir: boolean) => void; take: (f: Tile, open?: boolean) => void | Promise<void>; menu: (at: HTMLElement, f: Tile) => void; el?: HTMLElement | null } = $props();
  const MOST = 4;
  let all = $state(false), torn = $state.raw<ReadonlySet<string>>(new Set()), going = $state.raw('');
  const some = $derived(all ? files : files.slice(0, MOST)), rest = $derived(files.length - some.length);
  const seen = (f: Tile) => !f.gone && f.drawn && !torn.has(f.path), pictures = $derived(some.filter(seen)), others = $derived(some.filter((f) => !seen(f)));
  async function press(e: Event, f: Tile, open = false) { e.preventDefault(); if (going === f.path) return; going = f.path; try { await take(f, open); } finally { if (going === f.path) going = ''; } }
</script>

{#snippet words(f: Tile, under: string)}<span class="af-t"><b dir="auto">{shownName(f.name)}</b><small>{f.where ? `${shownName(f.where)} · ${under}` : under}</small></span>{/snippet}
<!-- (what a browser does with the link by itself — a press of the wheel, "save as" — is a download too: its address says so) -->
{#snippet get(f: Tile)}{@const name = shownName(f.name)}{#if f.gone}<span class="af-get"><i><Icon name={iconOf(f.name)} size="s" /></i>{@render words(f, t('af.goneShort'))}</span>
  {:else if f.size > MAX_FILE}<button type="button" class="ghost af-get" aria-label={t('af.showName', { name })} title={shownName(f.path, 400)} disabled={!show} onclick={() => show?.(f.path, false)}><i><Icon name={iconOf(f.name)} size="s" /></i>{@render words(f, t('af.big', { size: sizeWords(f.size) }))}<span class="af-go"><Icon name="folder" size="s" /></span></button>
  {:else}<a class="af-get" href={api.fsFileUrl(ws, f.path, true)} download={f.name} rel="noopener" aria-label={`${t('af.get', { name })}, ${sizeWords(f.size)}`} title={shownName(f.path, 400)} aria-busy={going === f.path || undefined} onclick={(e) => void press(e, f)}>{#if !seen(f)}<i><Icon name={iconOf(f.name)} size="s" /></i>{/if}{@render words(f, sizeWords(f.size))}<span class="af-go">{#if going === f.path}<span class="af-spin"></span>{:else}<Icon name="download" size="s" />{/if}</span></a>{/if}{/snippet}
{#snippet more(f: Tile)}<button type="button" class="ghost af-more" title={t('sec.more')} aria-label={t('af.more', { name: shownName(f.name) })} aria-haspopup="menu" onclick={(e) => menu(e.currentTarget, f)}><Icon name="more" size="s" /></button>{/snippet}

<div class="af" data-answer-files={files.length} bind:this={el}>
  {#if pictures.length}<div class="af-pics">{#each pictures as f (f.path)}{@const words = t('af.open', { name: shownName(f.name) })}<div class="af-file af-pic" data-file={f.path}>
    <a class="af-shot" href={api.fsFileUrl(ws, f.path)} target="_blank" rel="noopener" aria-label={words} title={words} onclick={(e) => void press(e, f, true)}><img src={api.fsFileUrl(ws, f.path)} alt="" loading="lazy" decoding="async" onerror={() => (torn = new Set([...torn, f.path]))} /></a>
    <div class="af-row">{@render get(f)}{@render more(f)}</div></div>{/each}</div>{/if}
  {#if others.length}<div class="af-files">{#each others as f (f.path)}<div class="af-file af-row" class:gone={f.gone} data-file={f.path}>{@render get(f)}{#if !f.gone}{@render more(f)}{/if}</div>{/each}</div>{/if}
  {#if rest > 0}<button type="button" class="ghost af-rest" onclick={() => (all = true)}><Icon name="chevD" size="s" />{t('af.rest', { n: rest })}</button>{/if}
</div>
