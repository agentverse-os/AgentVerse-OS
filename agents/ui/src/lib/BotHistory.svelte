<!-- "History" of one text of the bot: every change, whoever made it — a line the bot remembered, replaced or took out, its rewrite, the sleep, the owner's edit, a
     restore, an accepted proposal, a change made past the application — newest first, read when the fold opens and page by page, each worded from its fields;
     "before / after" shows the two texts, "bring this version back" brings the text after the change back (itself a change, with history). -->
<script lang="ts">
  import { botCtx, type HistEntry, type TextKey } from './botContext';
  import { msg } from './state.svelte';
  import { t, tn } from './i18n';
  import { toast } from './toast.svelte';
  import { stamp, lineDiff, unmark } from './botPanel';
  import Icon from './Icon.svelte';
  import BotFold from './BotFold.svelte';
  import BotLine from './BotLine.svelte';
  let { botId, file, last = null, count = null, open = $bindable(false), busy = false, onchanged }: { botId: string; file: TextKey; last?: HistEntry | null; count?: number | null; open?: boolean; busy?: boolean; onchanged: () => void } = $props();
  const PAGE = 8;
  let entries = $state<HistEntry[]>([]);
  let more = $state(false);
  let loading = $state(false);
  let err = $state('');
  let diffOf = $state<number | null>(null);
  let versions = $state<Record<number, { before: string | null; after: string | null }>>({});
  let restoring = $state<number | null>(null);
  async function page(reset: boolean) {
    loading = true;
    try { const r = await botCtx.history(botId, file, PAGE, reset ? undefined : entries[entries.length - 1]); entries = reset ? r.entries : [...entries, ...r.entries]; more = r.more; err = ''; }
    catch (e) { err = msg(e); }
    finally { loading = false; }
  }
  // read when the fold opens, and again when the text changed since (`last` moves)
  const lastKey = $derived(last?.key ?? 0);
  $effect(() => { if (open) { void lastKey; void page(true); } });
  const ICON: Record<string, string> = { remember: 'book', replace: 'edit', forget: 'trash', rewrite: 'refresh', sleep: 'moon', edit: 'edit', restore: 'refresh', accept: 'check', release: 'check' };
  const lines = (n: number) => tn('bp.lines', n);
  /** an entry in the panel's words, from its fields: "31 line → 12", the line added or taken out, the sleep's numbers */
  function words(e: HistEntry): string {
    const line = unmark(e.line ?? '')[0];
    const size = t('bp.hist.size', { before: lines(e.before_entries), after: e.after_entries });
    if (e.by === 'outside') return t('bp.hist.outside', { size });
    if (e.by === 'sleep' || e.op === 'sleep') return t('bp.hist.sleep', { added: e.added, merged: e.merged, replaced: e.replaced, removed: e.removed, size });
    if (e.by === 'owner') {
      if (e.op === 'restore') return t('bp.hist.restore', { when: e.restored_from ? stamp(e.restored_from) : '—' });
      if (e.op === 'accept') return t('bp.hist.accept', { text: line });
      // an entry the screening held, written as it was by the owner's "Write it"
      if (e.op === 'release') return t('bp.hist.release', { text: line });
      return t('bp.hist.owner', { size });
    }
    switch (e.op) {
      case 'remember': return t(file === 'owner' ? 'bp.hist.rememberOwner' : 'bp.hist.remember', { text: line });
      case 'replace': return t('bp.hist.replace', { old: e.old ? unmark(e.old)[0] : '…', text: line });
      case 'forget': return t('bp.hist.forget', { text: line });
      case 'rewrite': return t('bp.hist.rewrite', { size });
      default: return t('bp.hist.other', { op: e.op, size });
    }
  }
  async function toggleDiff(e: HistEntry) {
    if (diffOf === e.ts) { diffOf = null; return; }
    if (!versions[e.ts]) { try { versions = { ...versions, [e.ts]: await botCtx.version(botId, e) }; } catch (x) { err = msg(x); return; } }
    diffOf = e.ts;
  }
  async function back(e: HistEntry) {
    restoring = e.ts;
    try { await botCtx.restore(botId, e, 'after'); toast(t('bp.hist.backDone')); onchanged(); } catch (x) { err = msg(x); } finally { restoring = null; }
  }
</script>

<BotFold title={t('bp.hist')} summary={count != null ? (count ? tn('bp.hist.n', count) : t('bp.hist.none')) : last ? t('bp.hist.last', { when: stamp(last.ts) }) : t('bp.hist.none')} bind:open blk="hist-{file}">
  {#if !entries.length && !loading}<p class="none">{t('bp.hist.none')}</p>{/if}
  <ol class="hist">
    {#each entries as e (e.key)}
      {@const v = versions[e.ts]}
      <li class="he" data-op={e.op} data-by={e.by}>
        <span class="hi" aria-hidden="true"><Icon name={e.by === 'outside' ? 'alert' : e.by === 'sleep' ? 'moon' : ICON[e.op] ?? 'edit'} size="s" /></span>
        <div class="hb">
          <span class="ht num">{stamp(e.ts)}</span>
          <span class="hw">{words(e)}{#if (e.line && unmark(e.line)[1]) || (e.old && unmark(e.old)[1])}{' '}<BotLine chip />{/if}</span>
          {#if e.by === 'outside'}<span class="hint">{t('bp.outsideHint')}</span>{/if}
          <span class="ha">
            {#if e.has_before || e.has_after}<button type="button" class="xs ghost" aria-expanded={diffOf === e.ts} onclick={() => toggleDiff(e)}>{diffOf === e.ts ? t('bp.hist.hideDiff') : t('bp.hist.diff')}</button>{/if}
            {#if e.has_after}<button type="button" class="xs ghost" disabled={busy || restoring !== null} onclick={() => back(e)}>{restoring === e.ts ? t('bots.f.saving') : t('bp.hist.back')}</button>{/if}
          </span>
          {#if diffOf === e.ts && v}
            {#if v.before == null || v.after == null}<p class="none">{t('bp.hist.lost')}</p>
            {:else}
              {@const d = lineDiff(v.before, v.after)}
              <div class="diff" data-diff={e.key}>
                <div class="dh">{t('bp.hist.was')}</div>
                <pre class="dt">{#each d.was as l, i (i)}{#if l.gone}<del><BotLine text={l.text} /></del>{:else}<span><BotLine text={l.text} /></span>{/if}{/each}</pre>
                <div class="dh">{t('bp.hist.now')}</div>
                <pre class="dt">{#each d.now as l, i (i)}{#if l.added}<ins><BotLine text={l.text} /></ins>{:else}<span><BotLine text={l.text} /></span>{/if}{/each}</pre>
              </div>
            {/if}
          {/if}
        </div>
      </li>
    {/each}
  </ol>
  {#if more}<button type="button" class="xs ghost more" disabled={loading} onclick={() => page(false)}>{t('bp.hist.more')}</button>{/if}
  {#if loading && !entries.length}<p class="none" role="status">{t('common.loading')}</p>{/if}
  {#if err}<p class="ferr" role="alert">{err}</p>{/if}
</BotFold>

<style>
  .none { margin: 0; font-size: 12px; color: var(--fg-3); }
  .hist { list-style: none; margin: 0; padding: 0; display: flex; flex-direction: column; gap: 8px; min-width: 0; }
  .he { display: flex; gap: 8px; min-width: 0; font-size: 12px; line-height: 1.45; }
  .hi { flex: none; width: 16px; padding-top: 1px; color: var(--fg-3); display: inline-grid; justify-items: center; }
  .he[data-by="sleep"] .hi { color: var(--accent); }
  .he[data-by="outside"] .hi, .he[data-by="outside"] .hw { color: var(--warn); }
  .hb { flex: 1 1 auto; min-width: 0; display: flex; flex-direction: column; gap: 2px; }
  .ht { color: var(--fg-3); font-size: 11.5px; }
  .hw { color: var(--fg-2); overflow-wrap: anywhere; min-width: 0; }
  .ha { display: flex; flex-wrap: wrap; gap: 2px 4px; margin-left: -6px; }
  .ha button { color: var(--fg-3); }
  .ha button:hover { color: var(--fg-1); }
  .diff { display: flex; flex-direction: column; gap: 4px; margin-top: 4px; min-width: 0; }
  .dh { font-size: 11px; color: var(--fg-3); text-transform: uppercase; letter-spacing: .05em; }
  .dt { margin: 0; max-height: 220px; overflow: auto; padding: 6px 8px; border: 1px solid var(--line-1); border-radius: var(--r-1); background: var(--bg-2); font-family: var(--mono); font-size: 11px; line-height: 1.5; white-space: pre-wrap; overflow-wrap: anywhere; min-width: 0; }
  .dt > * { display: block; }
  .dt del { background: color-mix(in srgb, var(--bad) 14%, transparent); color: var(--fg-2); text-decoration: line-through; text-decoration-color: color-mix(in srgb, var(--bad) 60%, transparent); }
  .dt ins { background: color-mix(in srgb, var(--ok) 14%, transparent); color: var(--fg-1); text-decoration: none; }
  .more { align-self: flex-start; color: var(--fg-3); }
  .hint { font-size: 11px; color: var(--fg-3); line-height: 1.4; overflow-wrap: anywhere; }
  .ferr { margin: 0; font-size: 12px; color: var(--bad); overflow-wrap: anywhere; }
  @media (pointer: coarse) { .ha button, .more { min-height: 44px; } }
</style>
