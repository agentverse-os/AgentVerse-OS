<!-- The panel "Work" of a bot, the first tab of its right panel and of its sheet on a phone: what the bot thinks with (the engine, the model, the sign-in — the
     record's), its conversations (the former "Now": the mode, the model and the context of the one shown, how many are in a turn, the list), its tasks in groups —
     waiting for the owner, in progress, waiting for an event, planned, the closed ones folded —, its workers (they stand second, under what it thinks with:
     BotWorkers.svelte), the day's spend. The tasks come from the service's copy (data.botItems, read again at the hub's `bot_items`), so they are there for a
     stopped workspace too; a read that failed is said with the time of the last good one. A press on a task opens its conversation in the section and its card here
     (BotItemCard.svelte). A service from before the items: no block of them. A task that waits for the owner has the bot's question in a line under its title; a
     copy the adapter or the core does not keep yet says which of the two to update. "← Work" of a card gives the keyboard's focus to the line of that task. The
     bot's next wake by its waits (`next_wake_at` of the copy) under the head of its tasks — a stopped workspace's too, saying it wakes nothing until it runs, and
     with no time ahead promised; "Waiting for an event" in the colour of what waits for an event, as in the list. What each worker runs on, by the workspace's
     catalog of engines (read here while the workspace runs). At the bottom "Pause" and "Stop everything" with the pause the record says (BotPause.svelte; a service
     that names `bot_pause`); the next wake of a paused bot is "paused", not a time
     — it wakes when the pause is lifted. -->
<script lang="ts">
  import { tick, type Component } from 'svelte';
  import { data, ui, money, when, engineTitle, msg, ENGINES_RETRY_MS } from './state.svelte';
  import type { Bot, SessionInfo } from './api';
  import type { PanelContext, ThreadView } from './botContext';
  import { OPEN_ORDER, statusKey, type Item } from './botItems';
  import { now as nowSec } from './botWaits';
  import { signInOf } from './bots';
  import { engineSwitchOf, switchOpen } from './engineNext';
  import { botEngine } from './botEngine.svelte';
  import { t } from './i18n';
  import Icon from './Icon.svelte';
  import BotNow from './BotNow.svelte';
  import BotWorkers from './BotWorkers.svelte';
  import BotItemCard from './BotItemCard.svelte';
  import { jobsOn, levelOf, loadJobsBlock } from './botJobsLite';
  import BotPause from './BotPause.svelte';
  import { pauseOf } from './botPause';
  import { spendOf, spendPanelWords, switchOf, switchOwed, switchWords, switchTitle } from './botLimits';
  import { askWords, reqIcon, kindOf, limitsSaid } from './botRequests';
  let { bot, cx, ctxErr = '', onthread, onworker, onconv, onpaused }: { bot: Bot; cx: PanelContext | null; ctxErr?: string; onthread: (x: ThreadView) => void; onworker: (id: string) => void; onconv: (sub: string) => void; onpaused?: () => void } = $props();
  /** the owner's pause and its presses — only while the service names them */
  const pauses = $derived(data.knows('bot_pause') === true);
  // (…and not while the running workspace's agent is an older one: the pause does not hold there; everything is read before the
  // conditions: Svelte 5.57)
  const paused = $derived.by(() => { const p = pauseOf(bot); const now = cx?.now ?? null; const r = data.project(bot.workspace)?.status === 'running'; return pauses && !!p && !(r && !!now && !now.pausedKnown); });

  const copy = $derived(data.botItems[bot.id] ?? null);
  const running = $derived(data.project(bot.workspace)?.status === 'running');
  // the catalog of the workspace's engines: what a worker's mode means on its engine, whether its engine keeps a pool — read
  // while the workspace runs and answers, asked again once a minute at most; the effect hangs on the workspace's name and
  // state, not on the bot's record or the tree, which come anew at every read and frame
  const ws = $derived(bot.workspace);
  const up = $derived(data.project(ws)?.status === 'running' && data.project(ws)?.reachable !== false);
  $effect(() => { const w = ws; const u = up; if (!u) return; void data.loadEngines(w); const id = setInterval(() => void data.loadEngines(w), ENGINES_RETRY_MS); return () => clearInterval(id); });
  /** the card open on this panel: only this bot's (everything is read before the condition — Svelte 5.57 keeps what a
   *  derived value's last run read) */
  const card = $derived.by(() => { const o = ui.botItem; const id = bot.id; return o && o.bot === id ? o : null; });
  const reborn = $derived.by(() => { const r = data.itemsReborn; const id = bot.id; return r && r.bot === id ? r : null; });
  const open = $derived(copy?.supported ? copy.items : []);
  const groups = $derived(OPEN_ORDER.map(s => ({ s, list: open.filter(i => i.status === s) })).filter(g => g.list.length));
  const closed = $derived(copy?.supported ? copy.closed : []);
  /** the bot's next wake: when, whether its time is past (the wake waits in a queue, or for the workspace) */
  const wake = $derived.by(() => { const at = copy?.supported ? copy.next_wake_at : null; return at ? { at, past: at <= nowSec() } : null; });
  let closedOpen = $state(false);
  function openItem(it: Item) { ui.openItem(bot, it, copy?.epoch ?? null); }
  let workEl = $state<HTMLElement | null>(null);
  /** "← Work": the panel, and the owner at the line of the task he came from — or, when it is among the closed ones folded
   *  or gone, at what stands for it: the fold of the closed ones, the head of the tasks */
  async function back(n: number) {
    ui.botItem = null; await tick();
    const el = workEl?.querySelector<HTMLElement>(`[data-item-row="${n}"]`) ?? (closed.some(i => i.n === n) ? workEl?.querySelector<HTMLElement>('[data-item-closed-toggle]') : null) ?? workEl?.querySelector<HTMLElement>('[data-work-items] h4');
    el?.focus();
  }
  /** the sign-in of the bot's brain, in the form's words: the project's gate, an account by its name, the pool */
  const signIn = $derived.by(() => { const s = signInOf(bot.account); return s === 'gate' ? t('bots.f.signGate') : s === 'pool' ? t('bots.f.signPool') : data.accounts.find(a => a.id === bot.account)?.label ?? bot.account; });
  // ---- The bot's last new sign-in while it is not over (`account_switch` of its record at the service, the frame `bots`): how many of its
  // open conversations moved, wait for the end of a turn, the terminal, their process, failed, or wait for the workspace, its agent, the core
  const sw = $derived.by(() => { const s = switchOf(bot.account_switch); void data.accounts; return s && switchOwed(s) ? { title: switchTitle(s), words: switchWords(s) } : null; });
  // … and its new engine while the main chat is not there, or refused it — by the chat's own record too: the word of the bot's may be half a minute late
  const esw = $derived.by(() => { const x = engineSwitchOf(bot.engine_switch); const on = x?.chat ? (data.infoOf({ project: bot.workspace, kind: 'session', id: x.chat }) as SessionInfo | null)?.agent : null; return x && x.to !== on && (switchOpen(x) || x.state === 'message') ? x : null; });
  $effect(() => { if (esw) void botEngine.load().catch(() => {}); });
  // The core's spending stop: the service's verdict on the bot's workspace (`host_limit` of its record) — used up, the margin of its lifting,
  // what is left under the nearest stop limit; an older agent of the workspace (its context has no `now.host_limit`) does not hold the bot's
  // own turns by it. Of a workspace that does not run — only with a service that looks at its verdict there too (`data.spendSaid`); a service
  // from before asks the core about running workspaces alone, and a stopped one's verdict may be hours old (what a message to it comes to,
  // the core and the service say then). Everything is read before the conditions (Svelte 5.57)
  const spend = $derived(spendOf(bot));
  const spendWords = $derived.by(() => { const s = spend; const said = data.spendSaid(running); return s && said ? spendPanelWords(s) : ''; });
  const spendUnheld = $derived.by(() => { const s = spend; const r = running; const now = cx?.now ?? null; return !!s?.stop && r && !!now && !now.hostLimitKnown; });
  /** the stop holds the bot's own moves now: its adapter says so, or the record of its common chat — a wake of its waits goes once it lets go,
   *  at no time one can name (`next_wake_at: null`) */
  const spendHolds = $derived.by(() => { const h = cx?.now.host_limit?.holds === true; const chat = bot.chat_session ? (data.infoOf({ project: bot.workspace, kind: 'session', id: bot.chat_session }) as SessionInfo | null) : null; const w = chat?.waits_for; return h || w === 'host_limit'; });
  const model = $derived(`${(bot.model || t('rt.modelDefault')).replace(/^claude-/, '')}${bot.effort ? ` · ${bot.effort}` : ''}`);
  // ---- "The bot’s requests" — the last requests of its ledger, newest first: what was asked, what came of it, when. Only with a service that has the
  // requests; read while this view shows the bot and again at the hub's word (state.svelte.ts `watchLedger`) — no timer
  const reqOn = $derived(data.knows('bot_requests') === true);
  // (by the bot's id alone: its record is a new object at every read of the list, which is no reason to read the ledger)
  const botId = $derived(bot.id);
  $effect(() => { const id = botId; if (!reqOn) return; return data.watchLedger(id); });
  const ledger = $derived(reqOn ? data.botLedger[bot.id] ?? null : null);
  // the host's limits as it counts them now, in words — a counter near its limit in the warning's tone, one at it "used up"; a ledger that says none (a
  // service from before) — nothing
  const lim = $derived(ledger?.limits ? limitsSaid(ledger.limits) : null);
  // ---- "Jobs" — a chunk of their own (BotJobs.svelte with its card, form, store and words), loaded the first time this view shows a bot that has
  // them (the size of the main chunk): "loading" meanwhile, the words of a failure when the chunk does not come — asked again the next time the
  // view shows (everything is read before the conditions: Svelte 5.57)
  const jobsShown = $derived.by(() => { const k = data.knows('bot_jobs'); const l = levelOf(data.project(bot.workspace), 'bot_jobs'); return jobsOn(k, l); });
  let JobsBlock = $state.raw<Component<{ bot: Bot }> | null>(null);
  let jobsUnloaded = $state('');
  $effect(() => { const on = jobsShown; const had = !!JobsBlock; if (!on || had) return; let gone = false; jobsUnloaded = ''; loadJobsBlock().then((c) => { if (!gone) JobsBlock = c; }, (e) => { if (!gone) jobsUnloaded = msg(e); }); return () => { gone = true; }; });
  // ---- the day's spend, as "Now" had it: against the day's budget; under it what of it is an estimate, what is in no sum
  const now = $derived(cx?.now ?? null);
  const budget = $derived(now?.budget_day_usd ?? bot.budget_day_usd);
  const spent = $derived(now?.spend_day_usd ?? null);
  const pct = $derived(spent != null && budget > 0 ? Math.min(100, Math.round((spent / budget) * 100)) : 0);
  const spendNote = $derived.by(() => {
    if (!now) return '';
    const parts: string[] = [];
    if ((now.spend_day_est_usd ?? 0) > 0) parts.push(t('bp.now.est', { est: money(now.spend_day_est_usd ?? 0) }));
    if (now.spend_day_unpriced.length) parts.push(t('bp.now.unpriced', { models: now.spend_day_unpriced.join(', ') }));
    if (now.spend_day_no_usage.length) parts.push(t('bp.now.noUsage', { models: now.spend_day_no_usage.join(', ') }));
    if (now.spend_prices === 'none') parts.push(t('bp.now.noPrices'));
    else if (now.spend_prices === 'omitted') parts.push(t('bp.now.pricesOmitted'));
    else if (now.spend_prices === 'partial') parts.push(t('bp.now.pricesPartial'));
    return parts.join(' · ');
  });
</script>

{#snippet row(it: Item)}
  <li><button type="button" class="wrow" class:asks={!!it.ask} data-item-row={it.n} data-status={it.status} title={`${t('item.no', { n: it.n })} · ${it.title}`} onclick={() => openItem(it)}>
    <Icon name="task" size="s" /><span class="it">{it.title}</span><span class="iw {it.status}">{t(statusKey(it.status))}</span>
    <!-- what the bot asks, in a line of its own under the title: one line, cut -->
    {#if it.ask}<span class="iq" data-item-q>{it.ask.question}</span>{/if}
  </button></li>
{/snippet}

<div class="work" data-work bind:this={workEl}>
  {#if card}
    {#key `${bot.id}:${card.n}`}<BotItemCard {bot} n={card.n} {copy} {running} onback={() => { if (card) void back(card.n); }} {onconv} {onworker} />{/key}
  {:else}
    {#if reborn}
      <!-- the store was born anew: what of the owner's write reached the new list, and the service's words when it refused one -->
      {@const did = reborn.did}
      <div class="wnote" role="status" data-items-reborn><span>{did ? t(did.what === 'answered' ? 'item.rebornAnswered' : 'item.rebornClosed', { no: t('item.no', { n: did.n }), title: did.title }) : t('item.reborn')}{#if reborn.why}<span class="why" data-items-reborn-why>{reborn.why}</span>{/if}</span><button type="button" class="icon xs ghost" aria-label={t('common.close')} onclick={() => (data.itemsReborn = null)}><Icon name="x" size="s" /></button></div>
    {/if}
    <div class="wsec" data-work-think>
      <h4>{t('bp.work.think')}</h4>
      <div class="tkv"><span class="k">{t('bots.f.engine')}</span><span class="v" data-think-engine>{engineTitle(bot.agent || 'claude')}</span></div>
      <div class="tkv"><span class="k">{t('bots.f.model')}</span><span class="v mono" data-think-model>{model}</span></div>
      <div class="tkv"><span class="k">{t('bots.f.signIn')}</span><span class="v" data-think-signin>{signIn}</span></div>
      {#if esw && botEngine.said(esw)}<p class="hint" data-work-engine={esw.state}>{botEngine.said(esw)}</p>{/if}
      {#if sw}<p class="hint" data-work-switch>{sw.title} — {sw.words}</p>{/if}
    </div>
    <!-- who the bot works with — second, right under what it thinks with -->
    <BotWorkers workers={data.botWorkers(bot)} {bot} catalog={data.engines[bot.workspace] ?? []} fold={false} onopen={onworker} />
    <div class="wsec" data-work-convs>
      <h4>{t('bp.work.convs')}</h4>
      {#if cx}<BotNow {bot} {cx} {onthread} />
      {:else if ctxErr}<p class="hint" data-work-convs-error>{ctxErr}</p>
      {:else}<p class="hint" role="status">{t('common.loading')}</p>{/if}
    </div>
    {#if copy && copy.supported !== null}
      <div class="wsec" data-work-items>
        <h4 tabindex="-1">{t('bp.work.items')}{#if copy.supported && open.length}<span class="hn">{' · '}{t('item.openN', { n: open.length })}</span>{/if}</h4>
        {#if copy.supported === false}<p class="hint" data-items-unsupported={copy.why ?? ''}>{t(copy.why === 'agent' ? 'item.unsupportedAgent' : copy.why === 'core' ? 'item.unsupportedCore' : 'item.unsupported')}</p>
        {:else}
          <!-- the bot's next wake by its waits; a stopped workspace wakes nothing until it runs: a time that was due is said,
               one ahead is no promise -->
          {#if wake && paused}<p class="hint wake" data-next-wake="paused">{t('pz.w.nextPaused')}</p>
          {:else if spendHolds && (wake || open.some(i => !!i.wait))}<p class="hint wake" data-next-wake="spend">{t('hl.w.next')}</p>
          {:else if wake}<p class="hint wake" data-next-wake={wake.past ? 'past' : running ? 'soon' : 'stopped'}>{#if !running && !wake.past}{t('wait.nextStoppedBare')}{:else}{t(wake.past ? 'wait.nextPast' : 'wait.next', { at: when(wake.at) })}{#if !running}{t('wait.nextStopped')}{/if}{/if}</p>{/if}
          {#if copy.failed}<p class="wline" role="status" data-items-failed>{t('item.failed', { why: copy.failed })} {copy.at ? t('item.failedAt', { when: when(copy.at) }) : t('item.failedNever')}</p>
          {:else if copy.at == null}<p class="hint" data-items-unread>{running ? t('item.notRead') : t('item.notReadStopped')}</p>{/if}
          {#if copy.at != null}
            {#if !open.length}<p class="hint" data-items-none>{t('item.none')}</p>{/if}
            {#each groups as g (g.s)}
              <div class="grp" data-item-group={g.s}>
                <div class="gh">{t(`item.g.${g.s}`)}<span class="gn num">{g.list.length}</span></div>
                <ul class="rows">{#each g.list as it (`${copy.epoch ?? ''}:${it.n}`)}{@render row(it)}{/each}</ul>
              </div>
            {/each}
            {#if closed.length}
              <div class="grp" data-item-group="closed">
                <button type="button" class="gh fold" aria-expanded={closedOpen} data-item-closed-toggle onclick={() => (closedOpen = !closedOpen)}><Icon name="chevD" size="s" />{t('item.g.closed')}<span class="gn num">{closed.length}</span></button>
                {#if closedOpen}<ul class="rows">{#each closed as it (`${copy.epoch ?? ''}:${it.n}`)}{@render row(it)}{/each}</ul>{/if}
              </div>
            {/if}
          {/if}
        {/if}
      </div>
    {/if}
    {#if jobsShown}
      {#if JobsBlock}<JobsBlock {bot} />
      {:else}<div class="wsec" data-work-jobs data-jobs-lazy={jobsUnloaded ? 'failed' : 'loading'}><h4>{t('bj.title')}</h4>{#if jobsUnloaded}<p class="wline" role="status" title={jobsUnloaded}>{t('bj.lazyFailed')}</p>{:else}<p class="hint" role="status">{t('common.loading')}</p>{/if}</div>{/if}
    {/if}
    {#if reqOn}
      <div class="wsec" data-work-requests>
        <h4>{t('rq.w.title')}</h4>
        {#if ledger?.err}<p class="wline" role="status" data-requests-failed>{t('rq.w.failed', { why: ledger.err })}</p>{/if}
        {#if lim?.length}<p class="hint rq-lim" data-requests-limits>{#each lim as s, i}{#if i}{' '}{/if}{#if s.head}{s.head}{' '}{/if}{#each s.groups as g, j}{#if j}{'; '}{/if}{#each g as p, k}{#if k}{', '}{/if}<span class="rq-lc {p.tone}" data-limit={p.key} data-limit-tone={p.tone}>{p.words}</span>{/each}{/each}.{/each}</p>{/if}
        {#if !ledger || (!ledger.at && !ledger.err)}<p class="hint" role="status">{t('common.loading')}</p>
        {:else if ledger.at && !ledger.rows.length}<p class="hint" data-requests-none>{t('rq.w.none')}</p>
        {:else if ledger.rows.length}
          <ul class="rq-rows">{#each ledger.rows as r (r.key)}
            <li class="rq-row" data-req-row={r.request} data-req-kind={kindOf(r.kind) ?? 'other'} data-req-state={r.said.state}>
              <Icon name={reqIcon(r.kind)} size="s" /><span class="rq-h"><span>{askWords(r.kind)}</span>{' — '}<span class="rq-w {r.said.tone}">{r.said.words}{#if r.via.length}{': '}<span data-req-via={r.via.join(' ')}>{r.via.map(v => t(`rq.via.${v}`)).join(', ')}</span>{/if}</span></span>{#if r.at}<span class="rq-at">{when(Math.floor(r.at / 1000))}</span>{/if}
              {#if r.text}<span class="rq-d" title={r.text}>«{r.text}»</span>{/if}
            </li>{/each}</ul>
        {/if}
      </div>
    {/if}
    {#if spent != null}
      <div class="wsec" data-work-spend>
        <h4>{t('bp.work.spend')}</h4>
        <div class="spend" data-now-spend>
          <span class="v num">{budget > 0 ? t('bp.now.of', { spent: money(spent), limit: money(budget) }) : t('bp.now.noLimit', { spent: money(spent) })}</span>
          {#if budget > 0}<span class="bar" class:warn={pct >= 80} class:bad={pct >= 100} aria-hidden="true"><i style="width: {pct}%"></i></span>{/if}
        </div>
        {#if spendNote}<div class="hint" data-now-estimate>{spendNote}</div>{/if}
      </div>
    {/if}
    {#if spendWords || spendUnheld}
      <!-- the platform's spending limit: its verdict, and the way to the limits; an agent from before does not hold the bot by it -->
      <div class="wsec" data-work-limit={spend?.stop ? (spend.left != null && spend.left > 0 ? 'margin' : 'out') : 'left'}>
        <h4>{t('hl.w.title')}</h4>
        {#if spendWords}<p class="wl" class:stop={spend?.stop}><span>{spendWords}</span>{#if spend?.stop}<button type="button" class="xs ghost" data-work-limit-models onclick={() => { ui.section = 'models'; }}>{t('budget.open')}</button>{/if}</p>{/if}
        {#if spendUnheld}<p class="wline" role="status" data-work-limit-unheld>{t('hl.w.unheld')}</p>{/if}
      </div>
    {/if}
    {#if pauses}<BotPause {bot} {cx} {running} onchanged={onpaused} />{/if}
  {/if}
</div>

<style>
  .work { display: flex; flex-direction: column; gap: 14px; min-width: 0; font-size: 12.5px; }
  .wsec { display: flex; flex-direction: column; gap: 6px; min-width: 0; border-top: 1px solid var(--line-1); padding-top: 10px; }
  .wsec[data-work-think] { border-top: 0; padding-top: 0; }
  .wsec h4 { margin: 0; font-size: 12.5px; font-weight: 600; color: var(--fg-1); overflow-wrap: anywhere; }
  .wsec h4:focus { outline: none; }
  .hn { font-weight: 400; color: var(--fg-3); }
  .tkv { display: flex; align-items: baseline; gap: 10px; min-width: 0; }
  .tkv .k { flex: none; min-width: 72px; color: var(--fg-3); }
  .tkv .v { flex: 1 1 auto; min-width: 0; color: var(--fg-2); overflow-wrap: anywhere; }
  .tkv .v.mono { font-size: 12px; }
  .hint { margin: 0; font-size: 12px; line-height: 1.45; color: var(--fg-3); overflow-wrap: anywhere; }
  /* the words of a read that failed: what the service said, and the time of the list shown */
  .wline { margin: 0; padding: 6px 9px; border-radius: var(--r-1); background: var(--warn-soft); color: var(--fg-1); font-size: 12px; line-height: 1.45; overflow-wrap: anywhere; }
  .wnote { display: flex; align-items: flex-start; gap: 6px; padding: 6px 6px 6px 10px; border: 1px solid var(--warn); border-radius: var(--r-2); background: var(--warn-soft); color: var(--fg-1); font-size: 12px; line-height: 1.45; }
  .wnote > span { flex: 1 1 auto; min-width: 0; overflow-wrap: anywhere; padding-top: 2px; }
  .wnote .why { display: block; margin-top: 3px; color: var(--fg-2); }
  .wnote > button { flex: none; color: var(--fg-3); }
  .grp { display: flex; flex-direction: column; gap: 2px; min-width: 0; }
  .gh { display: flex; align-items: center; gap: 6px; font-size: 11px; font-weight: 600; letter-spacing: .04em; text-transform: uppercase; color: var(--fg-3); padding: 2px 0; }
  .gh .gn { font-weight: 500; letter-spacing: 0; }
  .gh.fold { width: 100%; justify-content: flex-start; height: auto; min-height: 24px; border: 0; background: transparent; cursor: pointer; }
  .gh.fold :global(svg) { transform: rotate(-90deg); transition: transform var(--dur); }
  .gh.fold[aria-expanded="true"] :global(svg) { transform: none; }
  .grp[data-item-group="needs_owner"] > .gh { color: var(--warn-text, var(--warn)); }
  /* what waits for an event: one colour here and in the list under the bot */
  .grp[data-item-group="waiting"] > .gh, .iw.waiting { color: var(--info-text, var(--info)); }
  .rows { list-style: none; margin: 0; padding: 0; display: flex; flex-direction: column; gap: 1px; min-width: 0; }
  /* a task in one line: the title is cut, the state stays whole */
  .wrow { display: flex; align-items: center; justify-content: flex-start; gap: 7px; width: 100%; height: auto; min-height: 28px; padding: 3px 6px; border: 0; border-radius: var(--r-1); background: transparent; color: var(--fg-2); font-size: 12.5px; text-align: left; }
  .wrow:hover { background: var(--bg-3); }
  .wrow > :global(svg) { flex: none; color: var(--fg-3); }
  .it { flex: 1 1 auto; min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .iw { flex: none; font-size: 11.5px; color: var(--fg-3); white-space: nowrap; }
  .iw.needs_owner { color: var(--warn-text, var(--warn)); } .iw.working { color: var(--fg-1); } .iw.done { color: var(--ok); }
  /* a task with a question: the question in a second line, under the title */
  .wrow.asks { flex-wrap: wrap; row-gap: 1px; }
  /* …the icon, the title and the state in the first line whatever the title's length: the title starts from nothing and takes what is
     left, cut (with its whole length as its basis a long title went to a line of its own under the icon in a panel of 300 px) */
  .wrow.asks > .it { flex-basis: 0; }
  .iq { flex: 1 0 100%; min-width: 0; padding-left: 21px; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; font-size: 11.5px; color: var(--fg-3); }
  /* "The bot’s requests" — what was asked and what came of it in a line (wrapping), when at its right; the bot's text in a line of its own, cut */
  .rq-rows { list-style: none; margin: 0; padding: 0; display: flex; flex-direction: column; gap: 5px; min-width: 0; }
  .rq-row { display: flex; flex-wrap: wrap; align-items: baseline; gap: 1px 7px; min-width: 0; color: var(--fg-2); font-size: 12px; line-height: 1.4; }
  .rq-row > :global(svg) { flex: none; align-self: center; color: var(--fg-3); }
  .rq-h { flex: 1 1 0; min-width: 0; overflow-wrap: anywhere; }
  .rq-w.ok { color: var(--ok); } .rq-w.warn { color: var(--warn-text, var(--warn)); } .rq-w.muted { color: var(--fg-3); }
  .rq-at { flex: none; font-size: 11.5px; color: var(--fg-3); white-space: nowrap; }
  .rq-d { flex: 1 0 100%; min-width: 0; padding-left: 21px; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; font-size: 11.5px; color: var(--fg-3); }
  /* the host's limits in words over the requests — near a limit the warning's tone, at it the word "used up" as well */
  .rq-lc.near, .rq-lc.full { color: var(--warn-text, var(--warn)); }
  .rq-lc.full { font-weight: 600; }
  .spend { display: flex; align-items: center; gap: 10px; flex-wrap: wrap; min-width: 0; color: var(--fg-2); }
  .spend .v { flex: none; white-space: nowrap; }
  .spend .bar { min-width: 40px; }
  /* the platform's spending limit: its words, a stop in the warning's tone; the way to the limits next to them */
  .wl { display: flex; align-items: flex-start; gap: 8px; margin: 0; color: var(--fg-2); font-size: 12px; line-height: 1.45; overflow-wrap: anywhere; }
  .wl > span { flex: 1 1 auto; min-width: 0; }
  .wl.stop { padding: 6px 6px 6px 9px; border-radius: var(--r-1); background: var(--warn-soft); color: var(--fg-1); }
  .wl > button { flex: none; }
  /* a finger, or a window as narrow as a phone (the one rule of the presses of the tasks and the questions) */
  @media (any-pointer: coarse), (max-width: 599px) { .wrow { min-height: 44px; font-size: 13.5px; } .gh.fold { min-height: 44px; } .wl > button { min-height: 44px; } }
</style>
