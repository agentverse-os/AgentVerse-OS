<!-- "Pause" and "Stop everything" of a bot (at the bottom of "Work" — "[ Pause ] [ Stop everything ]"), on a computer's right column and in a phone's sheet alike.
     Only while the service names `bot_pause` in its health: a service from before — nothing of it. The bot's record says the pause ("Paused since 14:05" /
     "Everything stopped at 14:05 — paused"); the context of the bot says how the adapter holds it (`now.paused`)
     — when the two differ for long enough that a read of the context came since, the pause (or its lifting) has not reached the workspace yet; an older agent says
     nothing of it, and the pause does not hold there at all. "Pause" ↔ "Lift the pause" — `POST /bots/{id}/pause`; "Stop everything" — a dangerous press, asked
     first in words of what it stops (`POST /bots/{id}/stop`). The answers and the refusals in the app's words (botPause.ts), in a live region: a screen reader says
     them. The context says which record the adapter's settings file is of (`now.settings_at`): of this very one — what differs is said at once (of a newer one than
     this device's — the device's record is behind: the list of the bots is read again and nothing is said); and what the adapter of a stopped workspace can of the
     pause (`adapter.bot_pause` of the workspace's record): "a pause will not hold at this workspace…" before its start, "after the start the bot may make a turn
     before the fresh settings reach it". -->
<script lang="ts">
  import { untrack } from 'svelte';
  import { data } from './state.svelte';
  import { agents, type Bot } from './api';
  import type { PanelContext } from './botContext';
  import { pauseOf, pauseWords, stoppedOf, stoppedWords, refusalWords, type Pause } from './botPause';
  import { oneLine } from './botWorkers';
  import { workerState } from './botPanel';
  import { t } from './i18n';
  import { adapterOf } from './botAdapter';
  import Icon from './Icon.svelte';
  let { bot, cx, running, onchanged }: { bot: Bot; cx: PanelContext | null; running: boolean; onchanged?: () => void } = $props();
  const p = $derived(pauseOf(bot));
  /** How long the record's pause and the adapter's may differ before it is said (s): the panel reads the context again every half
   *  a minute, and at once after the owner's press here */
  const SETTLE_S = 40;
  /** the pause has not reached the workspace — or its lifting has not: the record and the adapter's `now.paused` differ, the
   *  workspace runs, the adapter says the field, and the record changed longer ago than a read of the context takes (everything is
   *  read before the conditions: Svelte 5.57) */
  const behind = $derived.by(() => {
    const rec = p; const now = cx?.now ?? null; const known = !!now?.pausedKnown; const held = now?.paused ?? null; const r = running; const at = rec?.at ?? bot.updated_at ?? 0;
    const seen = now?.settings_at ?? null; const upd = bot.updated_at ?? null;
    if (!r || !now) return null;
    // (an older agent sends no `now.paused`: the pause the record says does not hold there at all)
    if (!known) return rec ? t('pz.oldAgent') : null;
    const differ = rec ? !held || held.by !== rec.by : !!held;
    // (the adapter's settings file is of this very record — `now.settings_at` equal to the record's `updated_at` —: what differs is
    // true now, and is said at once; of a record newer than this device's — this device's record is behind: it is read again
    // (`lagging`), and nothing is said; a file of a record before, no field, null — the margin, as before)
    if (seen != null && typeof upd === 'number' && seen > upd) return null;
    const fresh = seen != null && typeof upd === 'number' && seen === upd;
    if (!differ || (!fresh && Date.now() / 1000 - at < SETTLE_S)) return null;
    return rec ? t('pz.behind') : t('pz.behindLift');
  });
  /** the adapter has a record of the bot newer than this device's (`now.settings_at` past its `updated_at`): the list of the bots is read
   *  again (`GET /bots`), once for such a pair of times (state.svelte.ts `botBehind`), and nothing is said meanwhile */
  $effect(() => {
    const seen = cx?.now?.settings_at ?? null; const upd = bot.updated_at ?? null; const r = running; const id = bot.id;
    if (!r || seen == null || typeof upd !== 'number' || seen <= upd) return;
    untrack(() => data.botBehind(id, upd, seen));
  });
  /** the record says the pause, and the workspace runs an older agent (its context names no `now.paused`): the pause does not hold
   *  there — said so, not "Paused since …" */
  const unheld = $derived.by(() => { const rec = p; const now = cx?.now ?? null; const r = running; return !!rec && r && !!now && !now.pausedKnown; });
  /** What the adapter of a workspace that does not run can of the pause, as the service saw it last (`adapter.bot_pause` of the workspace's
   *  record) — said before its start: `none` — an agent from before the pause, it will not hold there at all; `late` — the pause holds
   *  (level 1), but after the start the bot may make a turn before the fresh settings: said while the record says the pause. Level 2 and
   *  on — nothing; the service never saw the adapter (`adapter: null`), or says nothing of it — nothing is claimed */
  const adapter = $derived.by(() => { const a = adapterOf(data.project(bot.workspace)); const r = running; const rec = p; if (r || !a) return null; return a.bot_pause < 1 ? 'none' : a.bot_pause === 1 && rec ? 'late' : null; });
  let busy = $state<'' | 'pause' | 'unpause' | 'stop'>('');
  let said = $state<{ text: string; bad: boolean } | null>(null);
  /** the record's pause the words under the presses are about: changed by something else since — another device, the hub's signal —,
   *  they go */
  let saidFor: string | null = null;
  const pauseKey = (x: Pause | null) => (x ? `${x.by}:${x.at ?? ''}` : '');
  $effect(() => { const k = pauseKey(p); untrack(() => { if (said && saidFor !== null && saidFor !== k) { said = null; saidFor = null; } }); });
  /** the record of the bot an answer carries, else the one there is */
  const answered = (b: unknown): Bot => (b && typeof b === 'object' && (b as Bot).id === bot.id ? (b as Bot) : bot);
  /** the service's record in an answer: this bot's, an object — the list of the bots takes it at once */
  function take(b: unknown) { if (b && typeof b === 'object' && (b as Bot).id === bot.id) data.bots = data.bots.map(x => (x.id === bot.id ? (b as Bot) : x)); }
  async function toggle() {
    // (the pause lifted is "Stop everything"'s: the workers it stopped stand — said with the answer; the app knows it at the
    // press)
    if (busy) return; const put = !p; const wasStop = p?.by === 'stop_all'; busy = put ? 'pause' : 'unpause'; said = null;
    try {
      const r = await agents.botPause(bot.id, put); take(r?.bot);
      // (the workspace is stopped: the pause reaches it at its start; "Pause" on a pause there — as it was)
      const stand = !put && wasStop && r?.changed !== false ? ` ${t('pz.stand')}` : '';
      said = { text: t(r?.settings === 'behind' ? (put ? 'pz.r.behind' : 'pz.r.behindLift') : r?.changed === false ? (put ? 'pz.r.already' : 'pz.r.notPaused') : put ? 'pz.r.put' : 'pz.r.lifted') + stand, bad: false };
      saidFor = pauseKey(pauseOf(answered(r?.bot)));
      onchanged?.();
    } catch (e) { said = { text: refusalWords(e), bad: true }; saidFor = pauseKey(p); }
    finally { busy = ''; }
  }
  /** the workers at work, for the words of the question: the adapter's count, else the tree's */
  const atWork = $derived(cx?.now.workers_active ?? data.botWorkers(bot).filter(w => workerState(w) === 'working' || workerState(w) === 'waiting').length);
  async function stopAll() {
    if (busy) return;
    const n = atWork;
    // (the workspace is stopped: nothing runs now; the pause goes there as a file, and the workspace does what "Stop everything" does
    // once it starts)
    if (!window.confirm(!running ? t('pz.confirmIdle', { name: bot.name }) : n > 0 ? t('pz.confirmN', { n, name: bot.name }) : t('pz.confirm', { name: bot.name }))) return;
    busy = 'stop'; said = null;
    try {
      const r = await agents.botStop(bot.id); take(r?.bot);
      // what the workspace said it stopped; it said nothing — stopped (nothing ran), or its agent did not answer: the service's words
      const s = stoppedOf(r?.stopped); const err = typeof r?.error === 'string' ? oneLine(r.error, 300) : '';
      said = s ? { text: stoppedWords(s), bad: false } : err ? { text: t('pz.r.stopErr', { error: err }), bad: true } : { text: t('pz.r.stopIdle'), bad: false };
      saidFor = pauseKey(pauseOf(answered(r?.bot)));
      onchanged?.();
    } catch (e) { said = { text: refusalWords(e), bad: true }; saidFor = pauseKey(p); }
    finally { busy = ''; }
  }
</script>

<div class="wsec pz" data-work-pause={p ? p.by : 'none'}>
  <h4>{t('pz.head')}</h4>
  {#if p}<p class="pst" data-pause-state={unheld ? 'unheld' : p.by}><Icon name={unheld ? 'alert' : 'pause'} size="s" /><span>{unheld ? t('pz.state.unheld') : pauseWords(p)}</span></p>{/if}
  {#if behind}<p class="pbh" role="status" data-pause-behind={!cx?.now.pausedKnown ? 'agent' : p ? 'put' : 'lift'}>{behind}</p>{/if}
  {#if adapter}<p class="pbh" role="status" data-pause-adapter={adapter}>{t(adapter === 'none' ? 'pz.ad.none' : 'pz.ad.late')}</p>{/if}
  <div class="acts">
    <button type="button" class="sm" data-pause-toggle={p ? 'lift' : 'put'} aria-label={t(p ? 'pz.b.unpauseOf' : 'pz.b.pauseOf', { name: bot.name })} title={t(p ? 'pz.b.unpauseHint' : 'pz.b.pauseHint') + (p?.by === 'stop_all' ? ` ${t('pz.stand')}` : '')} aria-disabled={busy ? 'true' : undefined} onclick={toggle}><Icon name={p ? 'play' : 'pause'} size="s" />{busy === 'pause' ? t('pz.b.pausing') : busy === 'unpause' ? t('pz.b.unpausing') : p ? t('pz.b.unpause') : t('pz.b.pause')}</button>
    <button type="button" class="sm danger" data-pause-stop aria-label={t('pz.b.stopOf', { name: bot.name })} title={t('pz.b.stopHint')} aria-disabled={busy ? 'true' : undefined} onclick={stopAll}><Icon name="square" size="s" />{busy === 'stop' ? t('pz.b.stopping') : t('pz.b.stop')}</button>
  </div>
  <!-- (live regions that are always there: their words come and go, so that a screen reader says them) -->
  <div class="live-slot" role="status" data-pause-said>{#if said && !said.bad}<p class="psd">{said.text}</p>{/if}</div>
  <div class="live-slot" role="alert" data-pause-refused>{#if said?.bad}<p class="psd bad">{said.text}</p>{/if}</div>
</div>

<style>
  .pz { display: flex; flex-direction: column; gap: 7px; min-width: 0; border-top: 1px solid var(--line-1); padding-top: 10px; }
  .pz h4 { margin: 0; font-size: 12.5px; font-weight: 600; color: var(--fg-1); }
  .pst { display: flex; align-items: flex-start; gap: 7px; margin: 0; font-size: 12.5px; line-height: 1.45; color: var(--fg-1); overflow-wrap: anywhere; }
  .pst > :global(svg) { flex: none; margin-top: 2px; color: var(--warn-text, var(--warn)); }
  .pbh { margin: 0; padding: 6px 9px; border-radius: var(--r-1); background: var(--warn-soft); color: var(--fg-1); font-size: 12px; line-height: 1.45; overflow-wrap: anywhere; }
  .acts { display: flex; flex-wrap: wrap; gap: 8px; min-width: 0; }
  .acts button { display: inline-flex; align-items: center; gap: 6px; max-width: 100%; height: auto; min-height: 28px; white-space: normal; text-align: left; }
  .acts button > :global(svg) { flex: none; }
  .psd { margin: 0; font-size: 12px; line-height: 1.45; color: var(--fg-2); overflow-wrap: anywhere; }
  .psd.bad { padding: 6px 9px; border-radius: var(--r-1); background: var(--bad-soft); color: var(--bad); }
  /* (a press that is busy stays where it is — `aria-disabled`, not `disabled`: the keyboard's focus is not lost on it) */
  .acts button[aria-disabled="true"] { opacity: .6; cursor: progress; }
  /* the light theme: the red of "Stop everything" and of a refusal darker — 4.5: 1 on its whites */
  /* (the classic scheme's light --bad, #d64545, is 4 : 1 on its whites; the other schemes' light --bad is dark enough) */
  :global(:root[data-scheme="classic"][data-theme="light"]) .acts button.danger, :global(:root[data-scheme="classic"][data-theme="light"]) .psd.bad { color: #b22e2e; }
  /* a finger, or a window as narrow as a phone: the presses 44 px, side by side while they fit, one under the other else */
  @media (any-pointer: coarse), (max-width: 599px) { .acts button { min-height: 44px; padding: 0 14px; } }
</style>
