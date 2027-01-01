<!-- "Workers" of the bot panel: the recent workers — title, state, when, cost — newest first, "all N" at the bottom; a row opens the
     worker's conversation. Everything here is what the tree of the workspace already carries (`data.botWorkers`). Under each line what
     the worker runs on (WorkerFacts.svelte: its engine, model, mode and what it means, way in, limit), and its turns without a price
     next to its price ("$0.40 + 2 turns without a price") — they are in no sum. Its price is what its engine named and what was
     estimated by the bot's table where the engine named none, the estimate said in words: "≈ $1.84 (estimated from tokens) + 2 turns
     without a price". Under its facts where it stands (WorkerProgress.svelte, the step it is at in its own words, its calls in the turn,
     since when, its last line) and, under its line, its own copy of the repository with the way to the Git panel (WorkerCopy.svelte: a
     press of its own, so not inside the line's button). The line's button is named by the worker's title and state; the rest of it —
     when, the price, the facts, where it stands — is its description (aria-describedby). The block stands second on "Work" and is two
     groups — "Now", the workers still in play (at work, waiting for the owner, standing at their limit while they go on by themselves),
     what waits for the owner first; and "Finished", the ones that are over (done, stopped, fallen), newest first, five and "all N",
     folded by a press. One the bot's pause, its day budget or the core's spending stop holds goes on by itself: "on hold", in "Now". A
     line has the mark of the worker's engine after the mark of its state, and what it asks the owner under its state ("waits for you:
     Edit · path") — one rule with the line over the field of the bot's chat and the list under the bot (workersView.ts). -->
<script lang="ts">
  import type { Bot, Engine, SessionInfo } from './api';
  import { activity, ago, costText, costNote, engineIcon, engineTitle } from './state.svelte';
  import { t, tn } from './i18n';
  import { workerState } from './botPanel';
  import { unpricedOf, factsOn, limitsNext, oneLine } from './botWorkers';
  import { rowOf, inPlay, byRank, workerDoes, type RowState } from './workersView';
  import Icon from './Icon.svelte';
  import BotFold from './BotFold.svelte';
  import WorkerFacts from './WorkerFacts.svelte';
  import WorkerProgress from './WorkerProgress.svelte';
  import WorkerCopy from './WorkerCopy.svelte';
  import { data } from './state.svelte';
  import { copyAt } from './botCopies';
  let { workers, bot, catalog = [], open = $bindable(false), fold = true, onopen }: { workers: SessionInfo[]; bot: Bot; catalog?: Engine[]; open?: boolean; fold?: boolean; onopen: (id: string) => void } = $props();
  const uid = $props.id();
  const SHOWN = 5;
  let all = $state(false);
  /** "Finished" is open until the owner folds it (while the panel lives) */
  let doneOpen = $state(true);
  // a worker waiting for the owner holds a place of the limit as one at work does
  const atWork = $derived(workers.filter(w => workerState(w) === 'working' || workerState(w) === 'waiting').length);
  /** a tick of the clock: moved on when what is said of a worker's limit changes with time (WorkerFacts.svelte has its own) */
  let tick = $state(0);
  $effect(() => {
    // (everything is read before the conditions: Svelte 5.57 keeps what an effect's last run read)
    void tick; const soon = limitsNext(workers, catalog, Date.now() / 1000);
    if (soon == null) return;
    const id = setTimeout(() => { tick++; }, soon * 1000 + 300);
    return () => clearTimeout(id);
  });
  /** A worker's state on its line: one the adapter stopped at its limit (its queue waits) stands at it — "stands at its limit",
   *  not "stopped" with the mark of one that ended its turn; an adapter from before
   *  — as it was (`factsOn`) */
  /** …and one that something else holds and that goes on by itself — the bot's pause, its day budget, the core's spending stop — is
   *  "on hold", not "stopped" with the mark of an end: it is not over (workersView.ts `rowOf`). The two groups: in play — what waits
   *  for the owner first; over — newest first, as the tree has them */
  const rows = $derived.by(() => { void tick; const list = workers; const cat = catalog; const b = bot; const now = Date.now() / 1000; return list.map(w => ({ w, ...rowOf(b, w, cat, now) })); });
  const live = $derived(rows.filter(x => inPlay(x.st, x.hold)).sort((a, b) => byRank(a.st, b.st)));
  const over = $derived(rows.filter(x => !inPlay(x.st, x.hold)));
  const overShown = $derived(all ? over : over.slice(0, SHOWN));
  // (the adapter's look at the bot's copies, where its route is read — how many of how many the bot may have, and that its record of
  // them does not read; everything is read before the conditions: Svelte 5.57)
  const look = $derived.by(() => { const k = data.botCopies[bot.id]; const r = data.copiesRouted(bot.workspace); const p = data.project(bot.workspace); return r && k?.state === 'ok' && p?.status === 'running' ? k.look : null; });
  const copiesN = $derived(look && !look.error && look.max != null ? t('wc.count', { n: look.copies.length, max: look.max }) : '');
</script>

{#snippet row(w: SessionInfo, st: RowState)}
  {@const np = unpricedOf(w)}
  {@const est = costNote(w.usage)}
  {@const pr = data.progressOf(bot.id, w.id)}
  {@const sw = st === 'limit' ? t('wk.state.limit') : st === 'held' ? t('wd.s.held') : t(`bp.wk.${st}`)}
  {@const d = `${uid}-${w.id}`}
  {@const does = st === 'waiting' ? workerDoes(bot, w) : null}
  <button type="button" class="wk" data-worker={w.id} data-state={st} aria-label={`${oneLine(w.label || w.title, 60) || w.id.slice(0, 8)} · ${sw}`} aria-describedby={`${d}-t ${d}-m`} onclick={() => onopen(w.id)}>
    <span class="wm {st}">{#if st === 'failed'}<Icon name="alert" size="s" />{:else if st === 'stopped'}<Icon name="check" size="s" />{:else if st === 'limit'}<Icon name="gauge" size="s" />{:else if st === 'held'}<Icon name="pause" size="s" />{:else}<span class="dot {st}"></span>{/if}</span>
    <span class="eng av {w.agent}" title={engineTitle(w.agent)} data-row-engine={w.agent} aria-hidden="true"><Icon name={engineIcon(w.agent)} size="s" /></span>
    <span class="wt"><span class="wn mono">{w.label || w.title}</span><span class="ws"><span class="sw {st}">{sw}</span>{' · '}<span id={`${d}-t`}>{ago(activity(w))} · <span class="num" data-worker-cost>{costText(w.usage)}{#if est}{' '}<span class="np" data-worker-estimate>({est})</span>{/if}{#if np}{' '}<span class="np" data-worker-unpriced={np}>{tn('wk.unpriced', np)}</span>{/if}</span></span></span><span class="wd" id={`${d}-m`}>{#if does?.kind === 'ask'}<span class="wq" data-worker-ask title={does.title}>{does.text}</span>{/if}{#if factsOn(catalog, w)}<WorkerFacts {w} {bot} {catalog} />{/if}{#if pr}<WorkerProgress p={pr} alive={w.alive} />{/if}</span></span>
  </button>
  {#if copyAt(w.cwd)}<div class="wcp"><WorkerCopy {w} bot={bot.id} project={bot.workspace} /></div>{/if}
{/snippet}

{#snippet body()}
  {#if look?.error}<p class="cerr" role="status" data-copies-error>{t('wc.unread', { why: look.error })}</p>{/if}
  {#if !workers.length}<p class="none">{t('bp.wk.none')}</p>
  {:else}
    <div class="grp" data-workers-group="now">
      <div class="gh">{t('wd.now')}<span class="gn num">{live.length}</span></div>
      {#if live.length}<div class="wks">{#each live as x (x.w.id)}{@render row(x.w, x.st)}{/each}</div>
      {:else}<p class="none" data-workers-now-none>{t('wd.nowNone')}</p>{/if}
    </div>
    {#if over.length}
      <div class="grp" data-workers-group="done">
        <button type="button" class="gh fold" aria-expanded={doneOpen} data-workers-done-toggle onclick={() => (doneOpen = !doneOpen)}><Icon name="chevD" size="s" />{t('wd.done')}<span class="gn num">{over.length}</span></button>
        {#if doneOpen}
          <div class="wks">{#each overShown as x (x.w.id)}{@render row(x.w, x.st)}{/each}</div>
          {#if over.length > SHOWN}<button type="button" class="xs ghost more" onclick={() => (all = !all)}>{all ? t('bp.wk.less') : t('bp.wk.all', { n: over.length })}</button>{/if}
        {/if}
      </div>
    {/if}
  {/if}
{/snippet}

{#if fold}
  <BotFold title={t('bp.wk')} summary={t('bp.wk.sum', { n: atWork, total: workers.length }) + (copiesN ? ` · ${copiesN}` : '')} bind:open blk="workers">{@render body()}</BotFold>
{:else}
  <div class="flat" data-blk="workers"><div class="fh"><b>{t('bp.wk')}</b><span class="muted" data-workers-total>· {workers.length}</span>{#if copiesN}<span class="muted" data-copies-count>· {copiesN}</span>{/if}</div>{@render body()}</div>
{/if}

<style>
  .flat { display: flex; flex-direction: column; gap: 8px; min-width: 0; border-top: 1px solid var(--line-1); padding-top: 10px; }
  .fh { display: flex; gap: 6px; font-size: 12.5px; flex-wrap: wrap; } .fh b { font-weight: 600; }
  .none { margin: 0; font-size: 12px; color: var(--fg-3); }
  /* the record of the copies does not read: the adapter's words, in the tone of a read that failed */
  .cerr { margin: 0; padding: 6px 9px; border-radius: var(--r-1); background: var(--warn-soft); color: var(--fg-1); font-size: 12px; line-height: 1.45; overflow-wrap: anywhere; }
  .wks { display: flex; flex-direction: column; gap: 1px; min-width: 0; }
  .wk { display: flex; align-items: flex-start; justify-content: flex-start; gap: 8px; width: 100%; height: auto; min-height: 34px; padding: 5px 6px; border: 0; border-radius: var(--r-1); background: transparent; color: var(--fg-2); text-align: left; white-space: normal; }
  .wk:hover { background: var(--bg-3); }
  .wm { flex: none; width: 14px; padding-top: 2px; display: inline-grid; place-items: center; color: var(--fg-3); }
  .wm.failed { color: var(--bad); }
  /* the mark of the worker's engine, after the mark of its state */
  .eng { flex: none; width: 18px; height: 18px; border-radius: 6px; }
  /* the two groups, "Now" and "Finished": a caption with its count, as the groups of the tasks have (BotWork.svelte) */
  .grp { display: flex; flex-direction: column; gap: 2px; min-width: 0; }
  .gh { display: flex; align-items: center; gap: 6px; font-size: 11px; font-weight: 600; letter-spacing: .04em; text-transform: uppercase; color: var(--fg-3); padding: 2px 0; }
  .gh .gn { font-weight: 500; letter-spacing: 0; }
  .gh.fold { width: 100%; justify-content: flex-start; height: auto; min-height: 24px; border: 0; background: transparent; cursor: pointer; }
  .gh.fold :global(svg) { transform: rotate(-90deg); transition: transform var(--dur); }
  .gh.fold[aria-expanded="true"] :global(svg) { transform: none; }
  /* what the worker asks the owner, under its state: one line, the colour of what waits */
  .wq { display: block; min-width: 0; font-size: 11.5px; line-height: 1.45; color: var(--warn-text, var(--warn)); overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .wt { flex: 1 1 auto; min-width: 0; display: flex; flex-direction: column; gap: 1px; }
  /* what the worker runs on and where it stands: the line's description, laid out as the lines above it */
  .wd { display: flex; flex-direction: column; gap: 1px; min-width: 0; } .wd:empty { display: none; }
  .wn { font-size: 12px; color: var(--fg-1); overflow-wrap: anywhere; min-width: 0; line-height: 1.35; }
  .ws { font-size: 11.5px; color: var(--fg-3); overflow-wrap: anywhere; }
  .sw.waiting { color: var(--warn); } .sw.failed { color: var(--bad); } .sw.working { color: var(--fg-2); }
  /* stopped at its limit: the colour of what waits, the mark of a limit */
  .sw.limit, .wm.limit, .sw.held, .wm.held { color: var(--warn-text, var(--warn)); }
  /* the turns without a price, after the price: in no sum */
  .np { color: var(--fg-3); white-space: nowrap; }
  .more { align-self: flex-start; color: var(--fg-3); }
  /* the copy under the worker's line, in the column of its text */
  .wcp { padding: 0 6px 4px 28px; min-width: 0; }
  @media (pointer: coarse) { .wk { min-height: 48px; padding: 8px; } .wn { font-size: 13px; } .more { min-height: 44px; } .gh.fold { min-height: 44px; } }
</style>
