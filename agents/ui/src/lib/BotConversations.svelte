<!-- The list of "Workspace conversations" on the bot panel: the conversations of the bot's workspace, the ticked ones
     first, then by activity — a state dot, the title (a long one wraps), the engine or "waits for you". "All conversations"
     — the list folded into one line with its counts, unfolding for viewing only; "Only selected" — a search, "tick all ·
     clear" and the list with checkboxes. The bot's own workers are not in the list; the line under it says how many there
     are. The scope and the write switch stand above, in the block's controls (BotSide.svelte), which also saves every tick. -->
<script lang="ts">
  import type { ConvItem, ConvSource } from './botContext';
  import { t, tn } from './i18n';
  import { retiredOf } from './adapters';
  import Icon from './Icon.svelte';
  let { conv, busy = false, ontick, onbulk }: { conv: ConvSource; busy?: boolean; ontick: (c: ConvItem) => void; onbulk: (on: boolean, ids: string[]) => void } = $props();
  const uid = $props.id();
  const SHOWN = 5;
  let unfolded = $state(false);
  let all = $state(false);
  let q = $state('');
  const selectable = $derived(conv.access.conversations === 'selected');
  // The order of the rows: the ticked ones first (the service sends them so; one that does not is put in order here), then
  // as the service sent them. It holds while the owner ticks in the rows in view — a row does not jump from under the
  // finger — and is taken anew when the view changes (the scope, a search, "show" / "fewer") or a conversation comes or
  // goes: a conversation ticked through a search stands among the first when the search is cleared.
  let order = { key: '', ids: [] as string[] };
  // the search belongs to "Only selected": the read-only list of "All conversations" is never filtered by a query left
  // there
  const needle = $derived(selectable ? q.trim().toLowerCase() : '');
  $effect(() => { if (!selectable) q = ''; });
  const rows = $derived.by(() => {
    const key = `${conv.access.conversations}|${needle}|${all}|${conv.items.map(c => c.id).sort().join(',')}`;
    if (order.key !== key) order = { key, ids: [...conv.items].sort((a, b) => Number(b.selected) - Number(a.selected)).map(c => c.id) };
    const by = new Map(conv.items.map(c => [c.id, c]));
    return order.ids.map(id => by.get(id)).filter((c): c is ConvItem => !!c);
  });
  const found = $derived(needle ? rows.filter(c => c.title.toLowerCase().includes(needle)) : rows);
  // a search shows every match: the matches are what the owner is looking for
  const list = $derived(all || needle ? found : found.slice(0, SHOWN));
  const rest = $derived(found.length - list.length);
  const counts = $derived([tn('bp.cv.n', conv.total), conv.working ? tn('bp.cv.working', conv.working) : '', conv.waiting ? tn('bp.cv.waiting', conv.waiting) : ''].filter(Boolean).join(' · '));
  /** the engine as the owner knows it: "Claude", "Codex", "Antigravity"; a retired one with its mark ("Gemini CLI ·
  retired") */
  const engine = (e: string) => (retiredOf(e) ? t('eng.retiredShort', { name: retiredOf(e) }) : e ? e.charAt(0).toUpperCase() + e.slice(1) : '—');
  const dot = (c: ConvItem) => (c.status === 'working' ? 'working' : c.status === 'waiting' ? 'waiting' : '');
</script>

{#snippet row(c: ConvItem)}
  <span class="dot {dot(c)}" aria-hidden="true"></span>
  <span class="ct">{c.title}</span>
  <span class="ce" class:wait={c.status === 'waiting'}>{c.status === 'waiting' ? t('bp.cv.waitsYou') : engine(c.engine)}</span>
{/snippet}

{#snippet items()}
  {#if !conv.items.length}<p class="example">{t('bp.cv.none')}</p>
  {:else if !found.length}<p class="example">{t('bp.cv.notFound')}</p>{/if}
  <ul class="cvl" id="{uid}-list" data-conv-list={selectable ? 'selected' : 'all'}>
    {#each list as c (c.id)}
      <li>
        {#if selectable}<label class="cv" data-conv={c.id} data-status={c.status}><input type="checkbox" checked={c.selected} disabled={busy} onchange={() => ontick(c)} />{@render row(c)}</label>
        {:else}<div class="cv" data-conv={c.id} data-status={c.status}>{@render row(c)}</div>{/if}
      </li>
    {/each}
  </ul>
  {#if rest > 0 || (all && found.length > SHOWN && !needle)}<button type="button" class="xs ghost more" data-conv-more aria-controls="{uid}-list" onclick={() => (all = !all)}>{all ? t('bp.wk.less') : t('bp.cv.more', { n: rest })}</button>{/if}
  {#if conv.own_workers}<p class="own" data-conv-own>{t('bp.cv.own', { n: conv.own_workers })}</p>{/if}
{/snippet}

<div class="cvs" data-conv-body>
  {#if selectable}
    <div class="find">
      <div class="search"><Icon name="search" size="s" /><input class="sm" type="search" placeholder={t('bp.cv.find')} aria-label={t('bp.cv.find')} autocomplete="off" spellcheck="false" bind:value={q} /></div>
      <span class="bulk"><button type="button" class="lnk" data-conv-all disabled={busy || !found.length} onclick={() => onbulk(true, found.map(c => c.id))}>{t('bp.cv.tickAll')}</button><span aria-hidden="true">·</span><button type="button" class="lnk" data-conv-none disabled={busy || !found.some(c => c.selected)} onclick={() => onbulk(false, found.map(c => c.id))}>{t('bp.cv.untick')}</button></span>
    </div>
    {@render items()}
  {:else}
    <button type="button" class="xs ghost tgl" data-conv-fold aria-expanded={unfolded} aria-controls="{uid}-list" onclick={() => (unfolded = !unfolded)}><Icon name="chevD" size="s" /> {counts}</button>
    {#if unfolded}{@render items()}{/if}
  {/if}
</div>

<style>
  .cvs { display: flex; flex-direction: column; gap: 6px; min-width: 0; }
  .find { display: flex; align-items: center; gap: 6px 10px; flex-wrap: wrap; min-width: 0; }
  /* on the computer's panel the search takes the row and the two links go under it; a wider sheet has them side by side */
  .find .search { flex: 1 1 150px; min-width: 0; }
  .find input { height: 28px; font-size: 12px; }
  .bulk { flex: none; display: inline-flex; align-items: center; gap: 5px; font-size: 11.5px; color: var(--fg-3); }
  .lnk { display: inline; height: auto; min-height: 0; padding: 0; border: 0; background: transparent; color: var(--accent); font: inherit; text-decoration: underline; text-underline-offset: 2px; cursor: pointer; }
  .lnk:disabled { color: var(--fg-3); text-decoration: none; cursor: default; }
  .cvl { list-style: none; margin: 0; padding: 0; display: flex; flex-direction: column; gap: 1px; min-width: 0; }
  .cv { display: flex; align-items: flex-start; gap: 8px; min-width: 0; min-height: 28px; padding: 4px 6px; border-radius: var(--r-1); font-size: 12px; line-height: 1.4; color: var(--fg-1); }
  label.cv { cursor: pointer; }
  label.cv:hover { background: var(--bg-3); }
  .cv input { flex: none; margin: 2px 0 0; }
  .cv .dot { margin-top: 5px; }
  .ct { flex: 1 1 auto; min-width: 0; overflow-wrap: anywhere; }
  .ce { flex: none; max-width: 40%; font-size: 11.5px; color: var(--fg-3); text-align: right; overflow-wrap: anywhere; }
  .ce.wait { color: var(--warn); }
  .more { align-self: flex-start; color: var(--fg-3); }
  .own { margin: 0; font-size: 11.5px; line-height: 1.45; color: var(--fg-3); overflow-wrap: anywhere; }
  .example { margin: 0; font-size: 11.5px; line-height: 1.45; color: var(--fg-3); font-style: italic; overflow-wrap: anywhere; }
  .tgl { align-self: flex-start; color: var(--fg-2); gap: 5px; display: inline-flex; align-items: center; justify-content: flex-start; height: auto; min-height: 24px; white-space: normal; text-align: left; }
  .tgl :global(svg) { transform: rotate(-90deg); transition: transform var(--dur); flex: none; }
  .tgl[aria-expanded="true"] :global(svg) { transform: none; }
  @media (pointer: coarse) {
    .find input { height: 44px; }
    .bulk { font-size: 13px; }
    .lnk { display: inline-flex; align-items: center; min-height: 44px; padding: 0 4px; }
    /* one line of 13 px stands in the middle of a 44 px row; a wrapped title grows down, its marks stay by the first line */
    .cv { min-height: 44px; padding: 12px 6px; font-size: 13px; }
    .cv input { margin: 0; width: 18px; height: 18px; }
    .cv .dot { margin-top: 5px; }
    .ce { font-size: 12.5px; }
    .tgl, .more { min-height: 44px; }
  }
</style>
