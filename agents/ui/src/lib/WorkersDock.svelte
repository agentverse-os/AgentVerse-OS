<!-- The line "Workers" over the field of a bot's chat: who the bot works with right now, seen without leaving its chat. Folded — one line: how many wait for the
     owner, fell, stand at their limit, work, and the marks of their engines at its end. Opened — a row a worker: its state, its engine, its name (a press opens its
     chat), what it is at, for how long, and its press — "Show" for one that waits for the owner, a stop for one at work, "×" that puts a fallen one away from the
     line (it stays in "Work"). Listed: the workers this chat started that are still in play — at work, waiting for the owner, at their limit, held by the bot's
     pause, its day budget or the core's spending stop — or fell; the ones that are over without an error are in "Work" alone. Nobody in play, nothing fell — no
     line. It stands where the shelf "In background" does and is built as it is (subagents.css, `.bgdock`); the shelf — the subagents and commands of the bot's own
     turn — stays a line of its own under it. Nothing new is read: the tree of the workspace, the inbox, where the bot's workers stand (`data.progressOf` — only
     while the line is open), the catalog of the workspace's engines (only while a worker of the chat carries a mark of a limit). A stop is the stop of the worker's
     own chat (`sessionInterrupt`); the bot's own turn is not touched. -->
<script lang="ts">
  import { api, type Bot, type SessionInfo } from './api';
  import { data, ui, msg, activity, ago, engineIcon, engineTitle, ENGINES_RETRY_MS } from './state.svelte';
  import { t, tn } from './i18n';
  import { toast } from './toast.svelte';
  import Icon from './Icon.svelte';
  import { opened } from './subOpen.svelte';
  import { clock } from './subagents';
  import { limitsNext, limitOf, oneLine } from './botWorkers';
  import { workerState } from './botPanel';
  import { workersSig, sinceTail } from './botProgress';
  import { rowOf, inPlay, byRank, chatWorkers, workerDoes, limitLine, type RowState, type Hold } from './workersView';
  import { away, putAway } from './workersDock.svelte';
  let { bot, chat }: { bot: Bot; chat: string } = $props();

  const key = $derived(`wdock:${chat}`);
  const ws = $derived(bot.workspace);
  const up = $derived(data.project(ws)?.status === 'running' && data.project(ws)?.reachable !== false);
  const mine = $derived(chatWorkers(bot, chat));
  // the catalog of the workspace's engines (whether a worker's engine keeps a pool: what is said of its limit) — read only while one of
  // this chat's workers that is not at work carries a mark of a limit still in force (the record keeps a mark for a week: one that is over
  // asks nothing) and the workspace runs and answers, asked again once a minute at most; the effect hangs on the workspace's name and
  // state, not on the bot's record
  const marked = $derived.by(() => { const list = mine; const now = Date.now() / 1000; return list.some(w => workerState(w) === 'stopped' && limitOf(w, false, now) != null); });
  $effect(() => { const w = ws; const u = up; const m = marked; if (!u || !m) return; void data.loadEngines(w); const id = setInterval(() => void data.loadEngines(w), ENGINES_RETRY_MS); return () => clearInterval(id); });
  const catalog = $derived(data.engines[ws] ?? []);
  /** a tick of the clock: moved on when what is said of a worker's limit changes with time */
  let tick = $state(0);
  $effect(() => {
    // (everything is read before the conditions: Svelte 5.57 keeps what an effect's last run read)
    void tick; const soon = limitsNext(mine, catalog, Date.now() / 1000);
    if (soon == null) return;
    const id = setTimeout(() => { tick++; }, soon * 1000 + 300);
    return () => clearTimeout(id);
  });
  /** the rows of the line: what is in play, and what fell and was not put away — what needs the owner first */
  const items = $derived.by(() => {
    void tick; const now = Date.now() / 1000; const cat = catalog; const list = mine;
    return list.map(w => ({ w, ...rowOf(bot, w, cat, now) }))
      .filter(x => inPlay(x.st, x.hold) || (x.st === 'failed' && !away(x.w.id, x.w.last_seq)))
      .sort((a, b) => byRank(a.st, b.st));
  });
  const count = (st: RowState) => items.filter(x => x.st === st).length;
  const nWorking = $derived(count('working'));
  const counts = $derived.by(() => {
    const w = count('waiting'), f = count('failed'), l = count('limit'), h = count('held'), r = nWorking;
    return [
      w ? { k: 'waiting', tone: 'wait', text: tn('wd.c.waiting', w) } : null, f ? { k: 'failed', tone: 'bad', text: tn('sa.c.failed', f) } : null,
      l ? { k: 'limit', tone: 'wait', text: tn('wd.c.limit', l) } : null, h ? { k: 'held', tone: 'wait', text: tn('wd.c.held', h) } : null,
      r ? { k: 'working', tone: '', text: tn('sa.c.working', r) } : null,
    ].filter((x): x is { k: string; tone: string; text: string } => !!x);
  });
  /** the mark of the folded line: something works — the mark of work; else what it waits for */
  const lead = $derived<RowState>(nWorking ? 'working' : count('waiting') ? 'waiting' : count('failed') ? 'failed' : count('limit') ? 'limit' : 'held');
  const engines = $derived([...new Set(items.map(x => x.w.agent))]);
  const total = $derived(data.botWorkers(bot).length);
  // where the bot's workers stand — what a row says of its plan and its step: read for this bot only while the line is open, has rows
  // and the workspace runs, again when one of them changes (state.svelte.ts `wantProgress`; released when the line is folded or goes).
  // Folded, the line says what the tree of the workspace has, and asks the adapter nothing
  const isOpen = $derived(opened[key] ?? false);
  const bid = $derived(bot.id);
  const sig = $derived(workersSig(data.botWorkers(bot)));
  const shown = $derived(items.length > 0);
  $effect(() => { const id = bid; const s = sig; const u = up; const on = shown && isOpen; if (id && u && on) return data.wantProgress(id, s); });
  // a clock of seconds for the turns that go on — only while the line is open and one of its rows shows one
  const turnAt = (w: SessionInfo): number | null => { const p = data.progressOf(bot.id, w.id); return p && p.open && w.alive && p.turnAt != null && !p.fromTail && !sinceTail(p) ? p.turnAt : null; };
  const clocks = $derived.by(() => { const o = isOpen; const any = items.some(x => x.st === 'working' && turnAt(x.w) != null); return o && any; });
  let nowMs = $state(Date.now());
  $effect(() => { if (!clocks) return; nowMs = Date.now(); const h = setInterval(() => (nowMs = Date.now()), 1000); return () => clearInterval(h); });

  const nameOf = (w: SessionInfo) => oneLine(w.label || w.title, 80) || w.id.slice(0, 8);
  const stateWord = (st: RowState) => (st === 'waiting' ? t('wd.s.waiting') : st === 'failed' ? t('wd.failed') : st === 'limit' ? t('wk.state.limit') : st === 'held' ? t('wd.s.held') : t('sa.s.working'));
  /** What a row says after the name: what the worker asks; that it fell and its last line; what holds it and when it goes on (the words of
   *  its facts), else its limit; how far along its plan is and the step it is at. Its own words stay text, one line */
  function lineOf(w: SessionInfo, st: RowState, hold: Hold | null): { head: string; tone: '' | 'bad' | 'wait'; rest: string; title: string } {
    const d = workerDoes(bot, w);
    if (st === 'waiting') return d?.kind === 'ask' ? { head: d.text, tone: 'wait', rest: '', title: d.title } : { head: t('wd.s.waiting'), tone: 'wait', rest: '', title: '' };
    if (st === 'failed') return { head: t('wd.failed'), tone: 'bad', rest: d && d.kind !== 'ask' ? d.text : '', title: d?.title ?? '' };
    if (st === 'limit' || st === 'held') { void tick; const l = hold?.text || (st === 'limit' ? limitLine(w, catalog, Date.now() / 1000) : ''); return { head: l || stateWord(st), tone: 'wait', rest: '', title: l }; }
    const plan = data.progressOf(bot.id, w.id)?.plan;
    return { head: plan ? t(plan.partial ? 'wp.planPart' : 'wp.plan', { done: plan.done, total: plan.total }) : '', tone: '', rest: d && d.kind !== 'ask' ? d.text : '', title: d?.title ?? '' };
  }
  const timeOf = (w: SessionInfo, st: RowState): string => { const at = st === 'working' ? turnAt(w) : null; return at != null ? clock(nowMs - at * 1000) : ago(activity(w)); };

  const open = (w: SessionInfo) => ui.openBot(bot.id, w.id);
  let stopping = $state<Record<string, boolean>>({});
  let busyAll = $state(false);
  /** the ones at work no stop is asked of yet: "Stop all" is for two of them or more */
  const stoppable = $derived(items.filter(x => x.st === 'working' && !stopping[x.w.id]).length);
  /** A stop asked for stays asked for a while after the workspace took it: the row says "working" until the tree says otherwise, and a
   *  second press would stop the turn the worker's queue starts next (the shelf's way, Chat.svelte `stopWork`). A stop that failed lets
   *  go at once */
  const STOP_HOLD_MS = 15000;
  const release = (id: string, ok: boolean) => { setTimeout(() => { delete stopping[id]; }, ok ? STOP_HOLD_MS : 0); };
  async function stop(w: SessionInfo) {
    if (stopping[w.id]) return;
    stopping[w.id] = true;
    let ok = false;
    try { await api.sessionInterrupt(bot.workspace, w.id); ok = true; toast(t('wd.stopped', { name: nameOf(w) }), 'info'); void data.loadWs(); }
    catch (e) { toast(t('wd.stopFailed', { why: msg(e) }), 'bad'); }
    finally { release(w.id, ok); }
  }
  /** "Stop all": the workers of this line that are at work — after the owner's "yes"; the bot's own turn goes on */
  async function stopAll() {
    const live = items.filter(x => x.st === 'working' && !stopping[x.w.id]).map(x => x.w);
    if (busyAll || live.length < 2) return;
    if (!window.confirm(t('wd.stopAllSure', { n: live.length }))) return;
    busyAll = true;
    for (const w of live) stopping[w.id] = true;
    const res = await Promise.allSettled(live.map(w => api.sessionInterrupt(bot.workspace, w.id)));
    res.forEach((r, i) => release(live[i].id, r.status === 'fulfilled'));
    busyAll = false;
    const bad = res.filter((r): r is PromiseRejectedResult => r.status === 'rejected');
    if (bad.length) toast(t('wd.stoppedPart', { done: live.length - bad.length, n: live.length, why: msg(bad[0].reason) }), 'bad'); else toast(t('wd.stoppedAll'), 'info');
    void data.loadWs();
  }
</script>

{#snippet mark(st: RowState)}
  {#if st === 'failed'}<Icon name="alert" size="s" />{:else if st === 'limit'}<Icon name="gauge" size="s" />{:else if st === 'held'}<Icon name="pause" size="s" />{:else}<span class="dot {st}"></span>{/if}
{/snippet}

{#if items.length}
  <details class="bgdock wdock" data-workers-dock data-n={items.length} open={isOpen} ontoggle={(e) => (opened[key] = e.currentTarget.open)}>
    <summary>
      <span class="chev"><Icon name="chevD" size="s" /></span>
      <span class="wst {lead}" aria-hidden="true">{@render mark(lead)}</span>
      <span class="lbl"><b>{t('wd.title')}</b></span>
      <span class="cnt" data-dock-counts title={counts.map(c => c.text).join(' · ')}>{#each counts as c, i (c.k)}{#if i}{' · '}{/if}<span class={c.tone} data-dock-count={c.k}>{c.text}</span>{/each}</span>
      <span class="engs" role="img" aria-label={t('wd.engines', { list: engines.map(e => engineTitle(e)).join(', ') })}>{#each engines as e (e)}<span class="eng av {e}" title={engineTitle(e)} data-dock-engine={e}><Icon name={engineIcon(e)} size="s" /></span>{/each}</span>
    </summary>
    <div class="bl">
      {#each items as x (x.w.id)}
        {@const w = x.w}
        {@const name = nameOf(w)}
        {@const ln = lineOf(w, x.st, x.hold)}
        <div class="bi wk" data-dock-worker={w.id} data-state={x.st}>
          <span class="wst {x.st}" role="img" aria-label={stateWord(x.st)}>{@render mark(x.st)}</span>
          <span class="eng av {w.agent}" title={[engineTitle(w.agent), w.model].filter(Boolean).join(' · ')} data-row-engine={w.agent}><Icon name={engineIcon(w.agent)} size="s" /><span class="vh">{engineTitle(w.agent)}</span></span>
          <button class="link nm ell" title={t('wd.open')} data-dock-open={w.id} onclick={() => open(w)}>{name}</button>
          <span class="now ell" title={ln.title || undefined} data-dock-line>{#if ln.head}<span class={ln.tone}>{ln.head}</span>{/if}{#if ln.head && ln.rest}{' · '}{/if}{ln.rest}</span>
          <span class="stat" data-dock-time>{timeOf(w, x.st)}</span>
          {#if x.st === 'waiting'}<button class="ghost xs show" data-dock-show={w.id} aria-label={t('wd.showOf', { name })} onclick={() => open(w)}>{t('wd.show')}</button>
          {:else if x.st === 'working'}<button class="ghost icon xs" data-dock-stop={w.id} disabled={stopping[w.id] || busyAll} title={t('sa.stop')} aria-label={t('sa.stopOf', { name })} onclick={() => stop(w)}><Icon name="square" size="s" /></button>
          {:else if x.st === 'failed'}<button class="ghost icon xs" data-dock-clear={w.id} title={t('wd.clear')} aria-label={t('wd.clearOf', { name })} onclick={() => putAway(w.id, w.last_seq)}><Icon name="x" size="s" /></button>
          {:else}<span class="nob"></span>{/if}
        </div>
      {/each}
      <div class="bf"><span class="muted ell" data-dock-foot>{t('wd.foot', { n: total })}</span><span class="sp"></span>{#if stoppable > 1}<button class="ghost xs danger" data-dock-stop-all disabled={busyAll} onclick={stopAll}>{t('wd.stopAll')}</button>{/if}</div>
    </div>
  </details>
{/if}

<style>
  /* the folded line: the name, the counts (cut when they do not fit), the engines of the listed workers at its end */
  .wdock > summary > .lbl { flex: none; }
  .wdock > summary > .cnt { flex: 1 1 auto; min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .wdock > summary > .cnt::before { content: '· '; color: var(--fg-3); }
  /* (over the shelf's own rule of the same weight in subagents.css: on a light theme what waits is read in the colour made for text) */
  .wdock .wait { color: var(--warn-text, var(--warn)); }
  .wdock .bad, .wdock .bf button.danger { color: var(--bad-text, var(--bad)); }
  .engs { display: inline-flex; gap: 3px; flex: none; }
  .eng { flex: none; width: 18px; height: 18px; border-radius: 6px; }
  /* the mark of a state, as the list under the bot and "Work" have it: a dot at work or waiting, a sign for a fall and a limit */
  .wst { flex: none; width: 14px; display: inline-grid; place-items: center; color: var(--fg-3); }
  .wst.failed { color: var(--bad); }
  .wst.limit, .wst.held { color: var(--warn-text, var(--warn)); }
  .bi > .show { flex: none; }
  .vh { position: absolute; width: 1px; height: 1px; padding: 0; margin: -1px; overflow: hidden; clip-path: inset(50%); white-space: nowrap; }
  /* a card of the canvas, narrower than a phone: the counts on a line of their own under the name, whole; the engines stay at the end of the first.
     (On a phone — 300 px and more — they stand in the line as anywhere, what waits for the owner first; cut, they are whole in their title and in
     the rows of the opened line) */
  @container work (max-width: 299.98px) {
    .wdock > summary { flex-wrap: wrap; row-gap: 0; padding-top: 5px; padding-bottom: 5px; }
    .wdock > summary > .lbl { flex: 1 1 0; }
    .wdock > summary > .cnt { order: 9; flex: 1 1 100%; padding-left: 40px; white-space: normal; overflow: visible; overflow-wrap: anywhere; }
    .wdock > summary > .cnt::before { content: none; }
  }
  @media (pointer: coarse) { .bi > .show { min-height: 44px; padding: 0 12px; } }
</style>
