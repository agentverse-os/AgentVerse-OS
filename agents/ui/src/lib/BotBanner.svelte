<!-- The strip of a worker's conversation: whose worker it is and the task the bot gave, with the way to the bot — to the conversation
     of the bot that started the worker, while that one is open (the worker's events come to it), else to the common chat. Shown
     wherever the conversation is open; the owner may still write to the worker himself — the bot sees it in the course of the task.
     Under it what the worker runs on (WorkerFacts.svelte: its engine, model, mode and what it means, way in, limit) and its price with
     the turns without one ("$0.40 + 2 turns without a price") — the estimate by the bot's table where its engine named no price in it
     and said ("≈ $1.84 (estimated from tokens)"). Then where the worker stands (WorkerProgress.svelte, the step it is at in its own
     words, its calls in the turn, since when, its last line), read again as its bot's workers change; its own copy of the repository
     (WorkerCopy.svelte), the press of the Git panel turning this very pane to its Git tab. A phone (a narrow screen under a finger):
     the strip is one line — "Pilot · plan 2/5 · copy … ▸" —, the press opens what is under it, as it is elsewhere; with the keyboard
     open it stays one line, whatever was opened — the feed keeps its room. A computer and a narrow window under a mouse — as it was. A
     low screen: the strip stands at the top of the composer's column beside the feed (SessionPane.svelte), one line as on a phone there
     too (`fold`). -->
<script lang="ts">
  import { ui, data, costText, costNote, ENGINES_RETRY_MS } from './state.svelte';
  import type { SessionInfo } from './api';
  import { t, tn } from './i18n';
  import Icon from './Icon.svelte';
  import BotAvatar from './BotAvatar.svelte';
  import WorkerFacts from './WorkerFacts.svelte';
  import WorkerProgress from './WorkerProgress.svelte';
  import WorkerCopy from './WorkerCopy.svelte';
  import { threadsOf } from './botThreads';
  import { unpricedOf, factsOn } from './botWorkers';
  import { workersSig } from './botProgress';
  import { copyAt } from './botCopies';
  let { info, fold = false }: { info: SessionInfo; fold?: boolean } = $props();
  const uid = $props.id();
  const b = $derived(info.bot?.kind === 'worker' ? data.bot(info.bot.id) : null);
  /** where "To the bot" leads: the conversation open next to the common chat that started this worker, else the common
  chat */
  const home = $derived.by(() => { const by = info.bot?.by; const open = threadsOf(b); return by && open.some(x => x.session === by) ? by : 'chat'; });
  /** …of one the bot started in a room: the room */
  const room = $derived.by(() => { const by = info.bot?.by; const bb = b; return by && bb ? data.roomOf(bb.workspace, by) : null; });
  const task = $derived((info.bot?.task || '').trim());
  const kind = $derived(b ? data.botStatus(b).kind : null);
  // the catalog of the workspace's engines: what the worker's mode means on its engine — read while the workspace runs and
  // answers, asked again once a minute at most; the effect hangs on the workspace's name and state, not on the tree
  const ws = $derived(b?.workspace ?? null);
  const up = $derived(!!ws && data.project(ws)?.status === 'running' && data.project(ws)?.reachable !== false);
  $effect(() => { const w = ws; const u = up; if (!w || !u) return; void data.loadEngines(w); const id = setInterval(() => void data.loadEngines(w), ENGINES_RETRY_MS); return () => clearInterval(id); });
  const np = $derived(unpricedOf(info));
  const est = $derived(costNote(info.usage));
  const catalog = $derived(b ? data.engines[b.workspace] ?? [] : []);
  /** an adapter from before: nothing new is said of the worker (botWorkers.ts `factsOn`) */
  const facts = $derived(factsOn(b ? data.engines[b.workspace] : null, info));
  // where the bot's workers stand: read for this bot while the strip is shown and the workspace runs, again when one of them
  // changes (state.svelte.ts `wantProgress`; its release when the strip goes, the bot changes or the workspace stops; everything
  // is read before the conditions: Svelte 5.57 keeps what an effect's last run read)
  const bid = $derived(b?.id ?? null);
  const sig = $derived(b ? workersSig(data.botWorkers(b)) : '');
  $effect(() => { const id = bid; const s = sig; const u = up; if (id && u) return data.wantProgress(id, s); });
  const progress = $derived(b ? data.progressOf(b.id, info.id) : null);
  // ---- a phone: one line, opened by a press (for this conversation; another one opens folded), folded while the keyboard is open
  const compact = $derived(fold || (ui.isPhone && ui.coarse));
  let openFor = $state<string | null>(null);
  const opened = $derived.by(() => { const o = openFor; const id = info.id; const k = ui.kbd; return o === id && !k; });
  const at = $derived(copyAt(info.cwd));
  const cv = $derived.by(() => { const a = at; const bb = b; return a && bb ? data.copyShown(bb, a) : null; });
  /** the one line: how far along its plan is, its copy — else the task */
  const line = $derived.by(() => {
    const pl = progress?.plan; const c = cv; const tk = task; const parts: string[] = [];
    if (pl) parts.push(t(pl.partial ? 'wp.planPart' : 'wp.plan', { done: pl.done, total: pl.total }));
    if (c) parts.push(c.gone ? t('wc.gone') : t('wc.copy', { title: c.branch }));
    if (!parts.length && tk) parts.push(tk);
    return parts;
  });
</script>

{#snippet more()}
  {#if facts}<span class="facts"><WorkerFacts w={info} bot={b!} {catalog} wide /><span class="cost num" data-worker-cost>{costText(info.usage)}{#if est}{' '}<span data-worker-estimate>({est})</span>{/if}{#if np}{' '}<span data-worker-unpriced={np}>{tn('wk.unpriced', np)}</span>{/if}</span></span>{/if}
  {#if progress}<span class="more"><WorkerProgress p={progress} alive={info.alive} wide /></span>{/if}
  <WorkerCopy w={info} bot={b!.id} project={b!.workspace} here />
{/snippet}

{#if b}
  <div class="bot-banner" class:compact data-bot-of={b.id}>
    <BotAvatar avatar={b.avatar} size={22} live={kind === 'stopped' ? null : b.id} state={kind} />
    {#if compact}
      <span class="txt">
        <!-- (the chevron of the panel's folds: to the right folded, down open) -->
        <button type="button" class="sum" aria-expanded={opened} data-strip-toggle onclick={() => (openFor = opened ? null : info.id)}>
          <Icon name="chevD" size="s" /><span class="sl">{#if opened}{t('bots.bannerBy')}{' '}<b>{b.name}</b>{#if task}<span class="task">{` · ${task}`}</span>{/if}{:else}<b>{b.name}</b>{#each line as s, i (i)}{` · ${s}`}{/each}{/if}</span>
        </button>
        {#if opened}<span class="bdet" id={uid}>{@render more()}</span>{/if}
      </span>
    {:else}
      <span class="txt">{t('bots.bannerBy')}{' '}<b>{b.name}</b>{#if task}<span class="task">{` · ${task}`}</span>{/if}
        {@render more()}
      </span>
    {/if}
    {#if room}<button class="sm ghost to-bot" data-to-room={room} onclick={() => ui.openRoom(room)}>{t('rm.open')} <Icon name="chevronRight" size="s" /></button>
    {:else}<button class="sm ghost to-bot" data-to-conv={home} onclick={() => ui.openBot(b!.id, home)}>{t('bots.toBot')} <Icon name="chevronRight" size="s" /></button>{/if}
  </div>
{/if}

<style>
  .bot-banner { display: flex; align-items: center; gap: 9px; flex: none; margin: 0 0 6px; padding: 6px 6px 6px 10px; border: 1px solid var(--line-2); border-radius: var(--r-2); background: var(--bg-2); font-size: 12.5px; color: var(--fg-2); min-width: 0; }
  .txt { flex: 1; min-width: 0; overflow-wrap: anywhere; line-height: 1.4; }
  .txt b { color: var(--fg-1); font-weight: 600; }
  /* what the worker runs on and its price, a line under whose worker it is */
  .facts { display: flex; flex-wrap: wrap; align-items: baseline; column-gap: 10px; row-gap: 1px; margin-top: 1px; min-width: 0; }
  /* the sum, what of it is an estimate, the turns without a price: each whole, a line breaks between them */
  .cost { font-size: 12px; color: var(--fg-3); }
  .cost > span { white-space: nowrap; }
  /* where the worker stands, a line under what it runs on */
  .more { display: block; margin-top: 1px; min-width: 0; }
  .to-bot { flex: none; color: var(--accent); gap: 2px; padding: 0 6px 0 8px; }
  .to-bot:hover { background: var(--accent-soft); color: var(--accent); }
  /* a phone: one line the height of a finger's press; what is under it, a press away */
  .bot-banner.compact { padding: 4px 4px 4px 10px; }
  .sum { display: flex; align-items: center; gap: 4px; width: 100%; height: auto; min-width: 0; padding: 0; border: 0; background: transparent; color: inherit; font: inherit; text-align: left; justify-content: flex-start; }
  .sum .sl { flex: 1; min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .sum[aria-expanded="true"] .sl { white-space: normal; overflow-wrap: anywhere; }
  .sum :global(svg) { flex: none; color: var(--fg-3); transform: rotate(-90deg); transition: transform var(--dur); }
  .sum[aria-expanded="true"] :global(svg) { transform: none; }
  .bdet { display: block; min-width: 0; padding-bottom: 4px; }
</style>
