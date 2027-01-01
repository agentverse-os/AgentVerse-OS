<!-- What a bot's worker runs on: its engine (the icon and the word), its model, its mode and what it means on that engine — the catalog's
     checks for the permission mode of its record, the owner's choice now first —, its way in, the limit it hit: "moving to a free account of
     the pool…" the first 90 s after the mark on an engine whose pool the core keeps, then "limit until 15:40". On the panel "Work" under a
     worker's line, and in the strip of the worker's own conversation (`wide`). Everything here is the workspace's word, said as text within
     bounds; a field the record does not have is not said. A worker the usage limit holds says when it goes on, in the words of its event
     `worker_limit` — "goes on at 14:00 (sign-in limit)", "stands: the limit still holds after 5 continuations", "goes on at midnight — the day
     budget", "stopped — goes on when the bot writes to it" (botPause.ts `workerHoldWords`: its record first, then what its bot was told) — in
     place of "limit until …"; the first 90 s of a pool, "moving…", as before. Its record says it itself — "stopped — goes on when it is
     written to" (`continues: false` of one not at work; "…; the usage limit of the sign-in holds until 16:00" only next to the limit's time),
     "goes on at 00:00 — the bot’s day budget" by `wait_until`. -->
<script lang="ts">
  import type { Bot, Engine, SessionInfo } from './api';
  import { engineTitle, engineIcon, whenWords } from './state.svelte';
  import { workerOf, rowOf, choiceOf, modeWord, modelOf, entryOf, limitOf, limitNext, poolOf, NO_CHECKS_MODE } from './botWorkers';
  import { workerHoldWords, pauseOf } from './botPause';
  import { recordSays } from './botAdapter';
  import { data } from './state.svelte';
  import { bounded } from './bounds';
  import { t } from './i18n';
  import Icon from './Icon.svelte';
  let { w, bot, catalog = [], wide = false }: { w: SessionInfo; bot: Bot; catalog?: Engine[]; wide?: boolean } = $props();
  /** a tick of the clock, moved on by a timer when what is said changes with it: the end of the time of a move, the reset of a
   *  limit (an hour away at most) */
  let tick = $state(0);
  // what the worker's mode means on its engine: the catalog's rows, or — not read — the mirror of the adapter's table
  // (botWorkers.ts `WORKER_MODES`, the mirror of `WORKER_MODES` in agentd/src/bots.rs: change them together)
  const ew = $derived(workerOf(catalog, w.agent));
  const model = $derived(modelOf(w));
  const mode = $derived(modeWord(w.permission_mode));
  const row = $derived(rowOf(ew, mode, choiceOf(bot.worker_mode)));
  /** the checks of its mode: its row's; a mode the table has no row for that means none on any engine — none, said so */
  const checks = $derived(row?.checks ?? (mode === NO_CHECKS_MODE ? 'none' : null));
  const entry = $derived(entryOf(w));
  // the limit by the clock of the moment it is counted — at every new mark (a frame of the hub brings the record anew) and at
  // every tick —, never by a time taken when the facts were made: a mark that comes while they are open moves at once
  const limit = $derived.by(() => { void tick; return limitOf(w, poolOf(ew, w.agent), Date.now() / 1000); });
  $effect(() => {
    // (everything is read before the conditions: Svelte 5.57 keeps what an effect's last run read)
    const l = limit; const at = bounded(w.limit_hit?.at, 'time'); void tick;
    if (!l) return;
    // the wait is counted from the clock: a run of this effect that comes late (another timer's, a tab put away) does not put
    // the change off; a reset more than a day off is looked at again within the hour
    const wait = limitNext(l, at, Date.now() / 1000);
    if (wait == null) return;
    const id = setTimeout(() => { tick++; }, wait * 1000 + 300);
    return () => clearTimeout(id);
  });
  // (what holds it and when it goes on — everything is read before the conditions: Svelte 5.57) (the bot's pause — "Stop everything"
  // called its workers' continuations off at its moment; the worker's queue and last activity, 3)
  const hold = $derived.by(() => {
    void tick; const told = data.workersSaid[bot.id]?.[w.id] ?? null; const pz = data.knows('bot_pause') === true ? pauseOf(bot) : null;
    // (its record says itself that it goes on by itself no more, or that the day budget puts it off; an adapter that says so — what the
    // bot was told of those is not looked at)
    const own = recordSays(data.project(bot.workspace));
    const read = [w.waits_for, w.limit_until, w.status, w.updated_at, w.queued?.length, w.limit_hit?.at, w.continues, w.wait_until]; void read;
    return workerHoldWords(w, told, Date.now() / 1000, pz, own);
  });
  /** the first 90 s of a pool it may be moving — not one whose going on is called off (`off`, `offSpend`, `offSettings`): it is at work no
   *  more, for the time of a move either */
  const moving = $derived(!!limit?.moving && !hold?.kind.startsWith('off'));
  const limitWords = $derived(!limit && !hold ? '' : moving ? t('wk.limit.moving') : hold ? hold.text : !limit ? '' : limit.until != null ? whenWords('wk.limit.until', limit.until) : t('wk.limit.bare'));
</script>

<!-- (in the strip a group named for a screen reader — a name on an element without a role is not given to one; on "Work" the
     facts are inside the button of the worker's line, which is named by its text) -->
<span class="wfacts" class:wide role={wide ? 'group' : undefined} aria-label={wide ? t('wk.facts') : undefined} data-worker-facts={w.id}>
  <span class="f eng" data-fact="engine" data-engine={w.agent}><span class="eic av {w.agent}" aria-hidden="true"><Icon name={engineIcon(w.agent)} size="s" /></span>{engineTitle(w.agent)}</span>
  {#if model}<span class="f mono" data-fact="model">{model}</span>{/if}
  {#if mode}<span class="f" data-fact="mode" data-mode={mode} data-checks={checks ?? ''}>{checks ? t(`wk.checks.${checks}`) : t('wk.mode', { mode })}</span>{/if}
  {#if entry}<span class="f" data-fact="entry" data-entry={entry}>{t(`wk.entry.${entry}`)}</span>{/if}
  {#if limitWords}<span class="f lim" data-fact="limit" data-moving={moving ? 'true' : 'false'} data-hold={!moving && hold ? hold.kind : undefined}>{limitWords}</span>{/if}
</span>

<style>
  /* the facts as one sentence that wraps as text does, a dot between two (a dot never starts a line of its own fact) */
  .wfacts { display: block; min-width: 0; font-size: 11.5px; line-height: 1.45; color: var(--fg-3); overflow-wrap: anywhere; }
  .wfacts.wide { font-size: 12px; }
  /* (a no-break space before the dot: it stays at the end of the fact before, a line breaks after it) */
  .f + .f::before { content: '\00a0· '; color: var(--fg-3); font-family: var(--font, inherit); }
  .f.mono { font-family: var(--mono); font-size: .95em; color: var(--fg-2); }
  .eng { color: var(--fg-2); white-space: nowrap; }
  .eic { width: 14px; height: 14px; margin-right: 4px; border-radius: 4px; display: inline-grid; place-items: center; vertical-align: -3px; }
  .lim { color: var(--warn-text, var(--warn)); }
</style>
