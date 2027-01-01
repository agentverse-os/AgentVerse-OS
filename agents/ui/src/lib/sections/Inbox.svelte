<script lang="ts">
  // Inbox: everything waiting for a human from all workspaces — permissions and agent questions answered right here, failed
  // and finished sessions. The bots' questions (`asks[]`): a card each, with the portrait and the name of the bot, its
  // workspace, the task, and the same view of the question as in the card of the task (BotAsk.svelte) — a question of a
  // stopped workspace too, its buttons off until it is started. An answer that went takes the card away at once (it does not
  // come back with a frame put together before it); a refusal that says the question is not the workspace's any more has the
  // task read from the workspace, and what it has now stands in the card until "Inbox" bring it themselves. "Open" opens the
  // bot, the task's conversation and its card. A card is the task's, not the question's: a question asked anew comes into the
  // same card, and the field the owner types in is not made anew under his hands; a question that went while he typed leaves
  // its card with his words, not sent, until he puts them away. A bot's conversation whose budget is used up (`waits_for:
  // "budget"` of its record in the tree): a card with the bot, the conversation and why — its events wait for the owner's
  // message —, and "Open the chat" (its name says which); it goes when the record says it waits no more.
  import { untrack, tick, onDestroy } from 'svelte';
  import { ui, data, actions, agentName, costText, costHint, ago, when, whenWords, runnable, cutOff } from '../state.svelte';
  import { t } from '../i18n';
  import Icon from '../Icon.svelte';
  import Md from '../Md.svelte';
  import BotAvatar from '../BotAvatar.svelte';
  import BotAsk from '../BotAsk.svelte';
  import BotAskLeft from '../BotAskLeft.svelte';
  import { liveIds } from '../botThreads';
  import { itemsApi, askKey, type AskEntry, type Item, type Closed } from '../botItems';
  import { staleRefusal, pendingOf, recordedWords } from '../botAsk.svelte';
  import { api, agents, type InboxItem, type MemoryCard, type LongCard, type ServerTrouble, type SessionInfo } from '../api';
  import { msg } from '../state.svelte';
  import { toast } from '../toast.svelte';
  import { memBytes, memSpan } from '../memory';
  import BotInboxCard from '../BotInboxCard.svelte';
  import FlowInboxCard from '../FlowInboxCard.svelte';
  import RequestCard, { leaveRequests } from '../RequestCard.svelte';
  import RoomInboxCard from '../RoomInboxCard.svelte';
  import { roomCalled, roomName, wantRoom } from '../roomPlace';
  import { inboxAct, convWords, type UndeliveredCard } from '../botInbox';
  import { threadsOf } from '../botThreads';
  let wsFilter = $state('all');
  // (a request of an agent — leave, a plan, a question of its engine — is a card of its own, RequestCard.svelte: the rooms of the bots have it too)
  onDestroy(leaveRequests);
  const list = $derived(data.inbox);
  const filt = (items: InboxItem[]) => items.filter(i => wsFilter === 'all' || i.project === wsFilter);
  const projects = $derived(Array.from(new Set([...(list?.waiting ?? []), ...(list?.failed ?? []), ...(list?.done ?? []), ...(list?.memory ?? []), ...(list?.long ?? []), ...data.asksOpen, ...data.roomsOpen, ...data.flowsOpen, ...data.budgetHeld.map(h => ({ project: h.bot.workspace })), ...data.undelivered.map(c => ({ project: c.entry.workspace }))].map(i => i.project).filter(Boolean))));
  // ---- "Not delivered" of the host's inbox (the group `undelivered`): a card each — the bot, the conversation, the workspace, what it was
  // and why it did not go — with "Retry" and "Remove"; it does not go by itself. A press takes the card away at once (it does not come back
  // with a frame put together before the press); what came of it stays in a live region with the keyboard's focus. The group stands after
  // what holds work — the bots' questions, a permission a conversation asks for —, and a long one is folded: its first cards, the rest
  // behind "N more", opened in place
  const undelivered = $derived(data.undelivered.filter(c => wsFilter === 'all' || c.entry.workspace === wsFilter));
  // (the bots whose questions stand here: their records say an answer not delivered at the question — read once, then at their signals)
  $effect(() => { const on = data.hasInbox(); const list = data.asksOpen; if (on) return untrack(() => data.showBotInbox(list.map(a => a.bot))); });
  /** so many cards of the group are shown before "N more" */
  const IB_SHOWN = 3;
  let ibAll = $state(false);
  const ibShown = $derived(ibAll ? undelivered : undelivered.slice(0, IB_SHOWN));
  $effect(() => { if (undelivered.length <= IB_SHOWN) untrack(() => { if (ibAll) ibAll = false; }); });
  let ibGroup = $state<HTMLElement | null>(null);
  /** "N more": the rest in place, the keyboard at the first card that came; "collapse" — back to the first ones, the keyboard at the
  press */
  async function ibFold() {
    const next = ibAll ? null : undelivered[IB_SHOWN]?.entry.n ?? null;
    ibAll = !ibAll; await tick();
    (next != null ? ibGroup?.querySelector<HTMLElement>(`.ibc[data-inbox="${next}"] button`) : ibGroup?.querySelector<HTMLElement>('[data-inbox-more]'))?.focus();
  }
  let ibBusy = $state<{ key: string; action: 'retry' | 'dismiss' } | null>(null);
  let ibSaid = $state<{ text: string; bad: boolean; title?: string } | null>(null);
  let ibLive = $state<HTMLElement | null>(null);
  async function ibAct(c: UndeliveredCard, action: 'retry' | 'dismiss') {
    if (ibBusy) return;
    ibBusy = { key: c.key, action }; ibSaid = null;
    try { const r = await inboxAct(c.entry, action); ibSaid = r; if (!r.bad) data.inboxActedOn(c.key); }
    finally { ibBusy = null; }
    await tick(); ibLive?.querySelector<HTMLElement>('[tabindex]')?.focus();
  }
  /** the conversation a card is of (botInbox.ts `convWords`: the bot's common chat, the title the service gives, as the tree has
   *  it, else its id); an answer whose item has no conversation known — its task by the number */
  function ibConv(c: UndeliveredCard): string {
    void data.bots; void data.ws;
    return convWords(c.entry) || (c.entry.kind === 'answer' && c.entry.item ? t('item.no', { n: c.entry.item }) : '');
  }
  /** "Open the chat": the bot in its section, on the conversation the record went to (one no longer open — the common
  chat) */
  function openIb(c: UndeliveredCard) {
    const b = data.bot(c.entry.bot); const chat = c.entry.chat;
    ui.openBot(c.entry.bot, b && chat && chat !== b.chat_session && threadsOf(b).some(x => x.session === chat) ? chat : 'chat');
  }
  // ---- the bots' conversations whose budget holds the bot's events for the owner's word
  const budgetCards = $derived(data.budgetHeld.filter(h => wsFilter === 'all' || h.bot.workspace === wsFilter));
  /** a conversation of a bot by its name: the common chat's own words, else the session's; its place in a room — the room's */
  const convName = (h: { bot: { workspace: string; chat_session: string | null }; session: SessionInfo }) => { const at = data.roomOf(h.bot.workspace, h.session.id); return h.bot.chat_session === h.session.id ? t('bots.chat') : at ? roomCalled(at, h.session) : h.session.label || h.session.title; };
  // memory watch: what it did last in a workspace and turns that have been silent for hours
  const byWs = <T extends { project: string }>(items: T[] | undefined) => (items ?? []).filter(i => wsFilter === 'all' || i.project === wsFilter);
  const memCards = $derived(byWs(list?.memory));
  const longCards = $derived(byWs(list?.long));
  // ---- the steps of the workflows that wait for the owner or fell: a card each, the longest waiting first; an answer takes it away at once (FlowInboxCard.svelte)
  const flowCards = $derived(byWs(data.flowsOpen));
  // ---- the rooms of the bots that stand until the owner presses or writes: a card each, the longest waiting first (RoomInboxCard.svelte). A bot who waits for his
  // leave in a room is among the requests, headed by the room's name and his: the names of the rooms are read once where one is said
  const roomCards = $derived(byWs(data.roomsOpen));
  const roomAt = (it: InboxItem): string | null => data.roomOf(it.project, it.session.id);
  $effect(() => { const named = [...(list?.waiting ?? []).map(roomAt), ...data.budgetHeld.map(h => data.roomOf(h.bot.workspace, h.session.id))]; untrack(() => { for (const id of new Set(named)) if (id) void wantRoom(id); }); });
  /** the title of a chat's card; of a bot's place in a room — "Release 1.4 · Owl" */
  const titleOf = (it: InboxItem): string => { const at = roomAt(it), name = at ? roomName(at, it.session) : ''; return name ? [name, data.botOf(it.session)?.name].filter(Boolean).join(' · ') : it.session.title; };
  // ---- the bots' questions
  /** a card is its task's: the bot, the epoch of its store, the number */
  const taskOf = (a: AskEntry) => `${a.bot}:${a.epoch ?? '0'}:${a.n}`;
  /** When the section first saw a question of each task (the time it was asked): the cards stand by it, those that waited
   *  longest first — and a question asked anew keeps its card where it was, for a card that moved would take the focus from
   *  the field the owner types in (looked at, not followed: it is written after "Inbox" change) */
  const firstAt: Record<string, number> = {};
  const asks = $derived.by(() => {
    const list = byWs(data.asksOpen);
    const at = (a: AskEntry) => firstAt[taskOf(a)] ?? a.ask.at ?? Infinity;
    return list.map((a, i) => ({ a, i })).sort((x, y) => at(x.a) - at(y.a) || x.i - y.i).map(x => x.a);
  });
  $effect(() => { for (const a of asks) { const k = taskOf(a); if (!(k in firstAt)) firstAt[k] = a.ask.at ?? Infinity; } });
  /** The questions this section has shown, by task (not followed: written when "Inbox" change) — and the cards of those
   *  that went while the owner's words for them were not sent: what he typed stays to be seen */
  let seen = $state<Record<string, AskEntry>>({});
  $effect(() => { const list = asks; untrack(() => { const next = { ...seen }; let changed = false; for (const a of list) if (next[taskOf(a)] !== a) { next[taskOf(a)] = a; changed = true; } if (changed) seen = next; }); });
  const left = $derived(Object.entries(seen).filter(([k, a]) => !asks.some(x => taskOf(x) === k) && (wsFilter === 'all' || a.project === wsFilter) && !!pendingOf(a.bot, a.n).text.trim()).map(([, a]) => a));
  /** What the workspace said of a task after a refusal of an answer to it (by `bot:n`): the task as it is there now and the
   *  epoch of its store, for the card of the question that was refused (`key`) — until "Inbox" bring that card no more */
  let fresh = $state<Record<string, { key: string; epoch: string | null; item: Item | null; words: string }>>({});
  /** The question a card shows: the one "Inbox" have, or — after a refusal — the one the workspace has now (asked anew in
   *  the same store); none — the workspace has no question on the task any more, or its store is another one */
  function shown(a: AskEntry): { ask: AskEntry['ask'] | null; epoch: string | null } {
    const f = fresh[`${a.bot}:${a.n}`];
    if (!f || f.key !== a.key) return { ask: a.ask, epoch: a.epoch };
    const same = !a.epoch || !f.epoch || a.epoch === f.epoch;
    return same && f.item?.ask ? { ask: f.item.ask, epoch: f.epoch ?? a.epoch } : { ask: null, epoch: a.epoch };
  }
  /** what the service said when an answer to a card was refused so: at what the workspace had after it — the new question
   *  (in the card that was refused, or in the one "Inbox" bring for it), or no question — and not under a later one */
  function refusal(a: AskEntry, ask: AskEntry['ask'] | null): string {
    const f = fresh[`${a.bot}:${a.n}`];
    return f && f.words && (ask?.id ?? null) === (f.item?.ask?.id ?? null) && (f.key === a.key || !!ask) ? f.words : '';
  }
  /** a workspace's status: the tree's when it has it, else the service's word in the card (it runs, or not) */
  const wsStatus = (a: AskEntry) => data.project(a.project)?.status ?? (a.running ? 'running' : 'stopped');
  let waitHead = $state<HTMLElement | null>(null);
  function asked(a: AskEntry, r: Closed, ask: number, epoch: string | null) {
    // the card goes with the buttons the owner was at: he is at the next question's card then — the one that stands where
    // this one stood —, or, with none, at the head of the column
    const at = (x: AskEntry) => firstAt[taskOf(x)] ?? x.ask.at ?? Infinity;
    const rest = asks.filter(x => taskOf(x) !== taskOf(a)); const next = rest.find(x => at(x) >= at(a)) ?? rest.at(-1) ?? null;
    data.askAnswered(a.key); data.askAnswered(askKey(a.bot, epoch, a.n, ask));
    // an answer recorded that waits for a conversation of the bot is not "sent": said so, with the way to the bot; one recorded in the
    // host's inbox and not with the bot yet — by its record
    const rec = recordedWords(r);
    if (rec) toast(rec, 'info', { label: t('ask.openBot'), run: () => ui.openBot(a.bot) });
    else if (r.waitsFor === 'chat') toast(t('ask.waitsChat'), 'info', { label: t('ask.openBot'), run: () => ui.openBot(a.bot) });
    else toast(r.changed ? t('ask.sentToast') : t('ask.sentSame'));
    data.botItemsChanged(a.bot);
    void tick().then(() => {
      if (document.activeElement && document.activeElement !== document.body) return;
      const el = next ? document.querySelector<HTMLElement>(`.inbox [data-ask-task="${taskOf(next)}"]`) : null;
      (el ?? waitHead)?.focus();
    });
  }
  /** A refusal that may say the question shown is not the workspace's now: the task is read from the workspace. Its words
   *  stand over what the card shows then only when that is another question or none, or another store — the same
   *  question read again has them at its options, once; a read that fails changes nothing */
  async function refusedAsk(a: AskEntry, was: number, status: number | null, words: string) {
    if (!staleRefusal(status)) return;
    data.botItemsChanged(a.bot);
    if (!data.hubLive) void data.loadInbox();
    const bk = `${a.bot}:${a.n}`;
    try {
      const r = await itemsApi.one(a.bot, a.n);
      const other = (r.item?.ask?.id ?? null) !== was || (!!a.epoch && !!r.epoch && a.epoch !== r.epoch);
      fresh = { ...fresh, [bk]: { key: a.key, epoch: r.epoch, item: r.item, words: other ? words : '' } };
    }
    catch (e) { if ((e as { status?: number }).status === 404) fresh = { ...fresh, [bk]: { key: a.key, epoch: a.epoch, item: null, words } }; }
  }
  /** "Open": the bot in its section, the task's conversation and its card */
  function openAsk(a: AskEntry) {
    const b = data.bot(a.bot);
    if (b) ui.openItem(b, { n: a.n, chat: a.chat }, a.epoch);
    else { ui.openBot(a.bot); ui.botItem = { bot: a.bot, n: a.n, epoch: a.epoch }; ui.showBotView('work'); }
  }
  let hidden = $state<Record<string, boolean>>({});
  let busyKey = $state('');
  let nowSecs = $state(Math.floor(Date.now() / 1000));
  $effect(() => { const iv = setInterval(() => (nowSecs = Math.floor(Date.now() / 1000)), 30000); return () => clearInterval(iv); });
  const memTitle = (c: MemoryCard) => (c.kind === 'killed' ? (c.note === 'manual' ? t('mem.killedManual') : c.note === 'host' ? t('mem.killedHost') : t('mem.killed')) : c.kind === 'oom' ? t('mem.oom') : t('mem.standing'));
  const memNote = (c: MemoryCard) => (c.note === 'notify' ? t('mem.noteNotify') : c.note === 'small' ? t('mem.noteSmall') : c.note === 'rate' ? t('mem.noteRate') : c.note === 'host' ? t('mem.noteHost') : '');
  function memLines(c: MemoryCard): string[] {
    const pct = Math.round(c.full60); const out: string[] = [];
    // a group of processes (a browser with its tabs) is named by one of them, the rest are counted
    const cmd = (c.procs ?? 0) > 1 ? t('mem.group', { cmd: c.cmd, n: (c.procs ?? 0) - 1 }) : c.cmd;
    if (c.kind === 'killed') { out.push(t('mem.proc', { cmd, rss: memBytes(c.rss), age: memSpan(c.age_secs) })); if (c.note === 'host') out.push(t('mem.hostShort', { secs: memSpan(c.stalled_secs) })); else if (c.note !== 'manual' && c.stalled_secs) out.push(t('mem.stood', { secs: memSpan(c.stalled_secs), limit: memBytes(c.limit), pct })); }
    else if (c.kind === 'oom') { out.push(c.cmd ? t('mem.procOom', { cmd: c.cmd, rss: memBytes(c.rss) }) : t('mem.procUnknown')); out.push(t('mem.limitOnly', { limit: memBytes(c.limit) })); }
    else { out.push(c.live ? t('mem.standsNow', { pct, secs: memSpan(c.stalled_secs + Math.max(0, nowSecs - c.at)), limit: memBytes(c.limit) }) : t('mem.stood', { secs: memSpan(c.stalled_secs), limit: memBytes(c.limit), pct })); if (c.cmd) out.push(t('mem.largest', { cmd, rss: memBytes(c.rss) })); const n = memNote(c); if (n) out.push(n); }
    if (c.session_title) out.push(t('mem.session', { title: c.session_title }));
    return out;
  }
  async function dismiss(key: string) {
    hidden[key] = true;
    try { await agents.inboxDismiss(key); } catch (e) { hidden[key] = false; toast(msg(e), 'bad'); }
  }
  async function killNow(c: MemoryCard) {
    if (busyKey || !window.confirm(t('mem.killConfirm', { project: c.project }))) return;
    busyKey = c.key;
    try { const a = await api.memoryKill(c.project); toast(t('mem.killDone', { project: c.project, cmd: a.cmd })); }
    catch (e) { toast(msg(e), 'bad'); }
    finally { busyKey = ''; }
  }
  async function interrupt(c: LongCard) {
    if (busyKey) return; busyKey = c.key;
    try { await api.sessionInterrupt(c.project, c.session.id); toast(t('long.interrupted', { title: c.session.title })); }
    catch (e) { toast(msg(e), 'bad'); }
    finally { busyKey = ''; }
  }
  /** Memory limit lives in the project parameters of Desktop */
  const openLimit = () => window.open(`${location.origin}/#projects`, '_blank', 'noopener');
  // ---- the server's troubles: of no workspace, so no filter takes them away. One that has passed stays a day — a push that is pressed later leads to it —,
  // and says nothing that was true only while it lasted: no numbers, no advice; a failed backup keeps its error
  const srvCards = $derived((list?.server ?? []).filter(c => !hidden[c.key]));
  /** hours up to two days, then days: as the push says it */
  const srvSpan = (secs: number) => (secs < 172800 ? t('time.h', { n: Math.floor(secs / 3600) }) : t('time.d', { n: Math.floor(secs / 86400) }));
  function srvTitle(c: ServerTrouble): string {
    if (c.kind === 'backup') return c.what !== 'snapshot' ? t(c.place === 'remote' ? 'srv.t.remote' : 'srv.t.local') : c.since && !c.over ? t('srv.t.snapshotFor', { time: srvSpan(nowSecs - c.since) }) : t('srv.t.snapshot');
    if (c.kind === 'pool') { const k = c.what === 'critical' ? 'srv.t.critical' : 'srv.t.full'; return c.over ? t(k) : t(`${k}At`, { pct: c.capacity }); }
    return c.kind === 'update' ? t('srv.t.update') : t('srv.t.unreadable', { list: t(`srv.l.${c.what}`) });
  }
  function srvLines(c: ServerTrouble): string[] {
    if (c.over) return [];
    if (c.kind === 'backup') return [c.since ? whenWords('srv.last', c.since) : t('srv.never')];
    if (c.kind === 'pool') return c.stopped ? [t('srv.stopped')] : c.backups ? [t('srv.stopsAt')] : c.what === 'critical' ? [t('srv.fullStops')] : [];
    if (c.kind === 'update') return [...(c.taken_back ? [t('srv.takenBack')] : []), t(c.build ? 'srv.builds' : 'srv.running', { build: c.build, running: c.running })];
    return [t(c.what === 'agents' || c.what === 'routines' ? 'srv.u.runs' : c.what === 'channels' || c.what === 'bindings' ? 'srv.u.notify' : 'srv.u.other')];
  }
  /** what to do about it, in one line: the backups are looked after in the Desktop, an unreadable record — by an agent the owner hands it to */
  function srvDo(c: ServerTrouble): string {
    if (c.over) return '';
    if (c.kind === 'backup') return t(c.what === 'snapshot' ? 'srv.do.snapshot' : 'srv.do.copy');
    if (c.kind === 'pool') return c.largest?.length ? t('srv.do.largest', { list: c.largest.map(d => `${d.name} — ${memBytes(d.used)}`).join(', ') }) : t('srv.do.pool');
    return c.kind === 'update' ? t('srv.do.update') : t('srv.do.unreadable', { record: c.record });
  }
  const openSystem = () => window.open(`${location.origin}/#system`, '_blank', 'noopener');
  $effect(() => { if (list && wsFilter !== 'all' && !projects.includes(wsFilter)) wsFilter = 'all'; });
  const who = (it: InboxItem) => `${it.project} · ${agentName(it.session.agent)}`;
  /** A living conversation of a bot — its common chat or one the owner opened next to it — opens in the section of bots ,
   * on that very conversation; any other — a closed conversation and a former chat too — in "Workspaces", where it is a
   * row of the tree. A bot's place in a room — the room */
  function openWaiting(it: InboxItem) {
    const b = it.session.bot?.kind === 'chat' ? data.botOf(it.session) : null; const sid = it.session.id;
    if (b && b.workspace === it.project && liveIds(b).has(sid)) ui.openBot(b.id, b.chat_session === sid ? 'chat' : sid);
    else ui.goto({ project: it.project, kind: 'session', id: sid });
  }
</script>

{#snippet askHead(a: AskEntry)}
  <div class="who"><Icon name="task" size="s" /><span class="ask-task">{t('item.no', { n: a.n })} · <b data-ask-title>{a.title}</b></span><span class="ask-ws">{a.project}</span><span class="sp"></span><button class="xs ghost" data-ask-open onclick={() => openAsk(a)}>{t('inbox.open')} <Icon name="arrowUR" size="s" /></button></div>
{/snippet}

<!-- the head of a chat that waits, fell or is done: its state, when, its workspace and engine in one line with "open" at its end, the name of the chat
     whole on a line of its own — app.css `.who.one` -->
{#snippet chatHead(it: InboxItem, dot: string, word: string, open: () => void)}
  {@const at = ago(it.session.updated_at || it.session.created_at)}
  {@const b = data.botOf(it.session)}
  <div class="who one"><span class="dot {dot}"></span><span class="w" title={[word, t('ux.lastActivity', { when: at }), who(it)].filter(Boolean).join(' · ')}>{[word, at, who(it)].filter(Boolean).join(' · ')}</span><span class="sp"></span><button class="xs ghost" onclick={open}>{t('inbox.open')} <Icon name="arrowUR" size="s" /></button></div>
  <div class="nm">{#if b}<BotAvatar avatar={b.avatar} size={18} title={b.name} cls="inbox-bot" />{' '}{/if}{titleOf(it)}</div>
{/snippet}

<main class="main">
  <div class="top">
    <button class="icon ghost burger" onclick={() => (ui.popen = !ui.popen)}><Icon name="menu" /></button>
    <div class="title"><h1>{t('sec.inbox')}</h1>{#if data.waitingCount}<span class="count warn">{data.waitingCount}</span>{/if}</div>
    <span class="sp"></span>
    {#if projects.length > 1 || wsFilter !== 'all'}
      <span class="seg hide-m"><button class:active={wsFilter === 'all'} onclick={() => (wsFilter = 'all')}>{t('panel.all')}</button>{#each projects as p (p)}<button class:active={wsFilter === p} onclick={() => (wsFilter = p)}>{p}</button>{/each}</span>
      <select class="sm only-m" aria-label={t('ux.projectFilter')} bind:value={wsFilter}><option value="all">{t('panel.all')}</option>{#each projects as p (p)}<option value={p}>{p}</option>{/each}</select>
    {/if}
  </div>
  <div class="content">
    {#if data.inboxError}<div class="load-warning" role="alert"><span>{list ? t('ux.refreshFailed') : t('ux.loadFailed')} {data.inboxError}</span><button disabled={data.inboxLoading} onclick={() => data.loadInbox()}>{t('common.retry')}</button></div>{/if}
    {#if list}
      <div class="inbox">
        <div class="col">
          <div class="h-sec" tabindex="-1" data-inbox-wait-head bind:this={waitHead}>{t('inbox.waitTitle')}</div>
          {#each srvCards as c (c.key)}
            {@const todo = srvDo(c)}
            <div class="item card-s mem srv" class:live={c.what === 'critical' && !c.over} class:over={!!c.over} data-srv-card={c.kind} data-key={c.key}>
              <div class="who"><Icon name={c.kind === 'pool' ? 'gauge' : c.kind === 'update' ? 'refresh' : 'alert'} size="s" /> {ago(c.first)} · <b>{t('srv.title')}</b>{#if c.over}<span data-srv-over>· {whenWords('srv.over', c.over)}</span>{/if}<span class="sp"></span><button class="xs ghost mem-hide" onclick={() => dismiss(c.key)}>{t('mem.hide')}</button></div>
              <div class="what"><b>{srvTitle(c)}</b></div>
              {#each srvLines(c) as line, i (i)}<div class="muted sm mem-line">{line}</div>{/each}
              {#if c.error?.text}<div class="muted sm mem-line">{whenWords('srv.error', c.error.at)}</div><div class="what"><code class="block" data-srv-error>{c.error.text}</code></div>{/if}
              {#if todo}<div class="sm" data-srv-do>{todo}</div>{/if}
              {#if c.kind === 'pool' && !c.over}<div class="acts"><button class="srv-system" onclick={openSystem}>{t('srv.system')} <Icon name="arrowUR" size="s" /></button></div>{/if}
            </div>
          {/each}
          {#each memCards.filter(c => !hidden[c.key]) as c (c.key)}
            <div class="item card-s mem {c.kind}" class:live={c.live} data-mem-card={c.kind} data-key={c.key} aria-busy={busyKey === c.key}>
              <div class="who one"><Icon name={c.kind === 'stalled' ? 'gauge' : 'alert'} size="s" /><span class="w" title={`${ago(c.at)} · ${c.project} · ${t('mem.title')}`}>{ago(c.at)} · <b>{c.project}</b> · {t('mem.title')}</span><span class="sp"></span><button class="xs ghost mem-hide" onclick={() => dismiss(c.key)}>{t('mem.hide')}</button></div>
              <div class="what"><b>{memTitle(c)}</b></div>
              {#each memLines(c) as line, i (i)}<div class="muted sm mem-line">{line}</div>{/each}
              <div class="acts">
                {#if c.can_kill}<button class="danger mem-kill" disabled={!!busyKey} onclick={() => killNow(c)}>{t('mem.kill')}</button>{/if}
                {#if c.session}<button class="mem-open" onclick={() => ui.goto({ project: c.project, kind: 'session', id: c.session! })}>{t('mem.openSession')} <Icon name="arrowUR" size="s" /></button>{/if}
                <button class="ghost mem-limit" onclick={openLimit}>{t('mem.limit')}</button>
              </div>
            </div>
          {/each}
          {#each longCards.filter(c => !hidden[c.key]) as c (c.key)}
            <div class="item card-s long" data-long-card={c.session.id} data-key={c.key} aria-busy={busyKey === c.key}>
              <div class="who one"><Icon name="gauge" size="s" /><span class="w">{t('long.title', { time: memSpan(nowSecs - c.since) })} · {c.project}</span><span class="sp"></span><button class="xs ghost long-mute" onclick={() => dismiss(c.key)}>{t('long.mute')}</button></div>
              <div class="nm">{c.session.title}</div>
              <div class="what">{#if c.tool}<Icon name="terminal" size="s" /><code class="block">{c.tool}</code>{:else}{t('long.noTool', { when: when(c.since) })}{/if}</div>
              <div class="acts"><button class="primary long-open" onclick={() => ui.goto({ project: c.project, kind: 'session', id: c.session.id })}>{t('long.open')}</button><button class="ghost danger long-interrupt" disabled={!!busyKey} onclick={() => interrupt(c)}>{t('long.interrupt')}</button></div>
            </div>
          {/each}
          <!-- the bots' questions: those that waited longest first -->
          {#each asks as a (taskOf(a))}
            {@const v = shown(a)}
            {@const said = refusal(a, v.ask)}
            <div class="item card-s ask-card" tabindex="-1" data-ask-key={a.key} data-ask-task={taskOf(a)} data-ask-bot={a.bot}>
              {@render askHead(a)}
              <div class="ask-body">
                <!-- the service's words over the question: a live region that is always there -->
                <p class="err said" role="status" data-ask-said>{#if said}<span data-ask-refused>{t('ask.refused', { why: said })}</span>{/if}</p>
                {#if v.ask}
                  {@const ask = v.ask}
                  {@const ep = v.epoch}
                  <BotAsk bot={{ id: a.bot, name: a.name || data.bot(a.bot)?.name || '', avatar: a.avatar || data.bot(a.bot)?.avatar || null }} n={a.n} {ask} epoch={ep} status={wsStatus(a)} reachable={data.project(a.project)?.reachable ?? null} workspace={a.project} onanswered={(r) => asked(a, r, ask.id, ep)} onrefused={(s, w) => refusedAsk(a, ask.id, s, w)} />
                {:else}
                  <!-- the workspace has no such question any more (answered elsewhere, the task closed, a store born anew): the
                       question it was, and no buttons -->
                  <p class="muted sm" data-ask-gone>{a.ask.question}</p>
                  <BotAskLeft bot={a.bot} n={a.n} />
                {/if}
              </div>
            </div>
          {/each}
          <!-- the rooms of the bots that stand -->
          {#each roomCards as c (c.key)}<RoomInboxCard {c} />{/each}
          <!-- the steps of the workflows that wait or fell -->
          {#each flowCards as c (c.key)}<FlowInboxCard {c} />{/each}
          <!-- a bot's conversation whose budget is used up: its events wait for the owner's message -->
          {#each budgetCards as h (`${h.bot.workspace}:${h.session.id}`)}
            <div class="item card-s budget-card" data-budget-card={h.session.id} data-budget-bot={h.bot.id}>
              <div class="who"><BotAvatar avatar={h.bot.avatar} size={18} title={h.bot.name} cls="inbox-bot" /><span class="ask-task"><b data-budget-bot-name>{h.bot.name}</b>{' · '}<span data-budget-conv>{convName(h)}</span></span><span class="ask-ws">{h.bot.workspace}</span><span class="sp"></span><button class="xs ghost" data-budget-open aria-label={t('wait.budget.open', { bot: h.bot.name, conv: convName(h) })} onclick={() => ui.openBot(h.bot.id, h.bot.chat_session === h.session.id ? 'chat' : h.session.id)}>{t(data.roomOf(h.bot.workspace, h.session.id) ? 'rm.open' : 'item.openConv')} <Icon name="arrowUR" size="s" /></button></div>
              <div class="what"><Icon name="wallet" size="s" /> <span>{t('wait.budget.overBare')}</span></div>
            </div>
          {/each}
          <!-- a question that went while the owner typed his answer to it: its card stays with his words, not sent -->
          {#each left as a (taskOf(a))}
            <div class="item card-s ask-card left" data-ask-left={taskOf(a)} data-ask-bot={a.bot}>
              {@render askHead(a)}
              <p class="muted sm" data-ask-gone>{a.ask.question}</p>
              <BotAskLeft bot={a.bot} n={a.n} />
            </div>
          {/each}
          {#each filt(list.waiting) as it (it.session.id)}
            {#each it.pending ?? [] as p (p.request_id)}
              <RequestCard {it} {p}>{#snippet head()}{@render chatHead(it, 'waiting', t('inbox.waits'), () => openWaiting(it))}{/snippet}</RequestCard>
            {/each}
          {/each}
          <!-- "Not delivered" of the host's inbox: what the owner sent a bot and the bot did not get — until he sends it again or removes it;
               after the conversations that wait for the owner's decision (they hold work), a long group folded after its first cards -->
          {#if undelivered.length}<div class="h-sec ib-head" data-inbox-undelivered={undelivered.length}>{t('ib.group')} · {undelivered.length}</div>{/if}
          <div class="ib-group" bind:this={ibGroup}>
          {#each ibShown as c (c.key)}
            <BotInboxCard entry={c.entry} running={c.running} inbox busy={ibBusy?.key === c.key ? ibBusy.action : null} onact={(_, a) => ibAct(c, a)}>
              {#snippet head()}<div class="who"><BotAvatar avatar={c.avatar || data.bot(c.entry.bot)?.avatar || ''} size={18} title={c.name} cls="inbox-bot" /><span class="ask-task"><b data-inbox-bot>{c.name || data.bot(c.entry.bot)?.name || ''}</b>{#if ibConv(c)}{' · '}<span data-inbox-conv title={ibConv(c)}>{ibConv(c)}</span>{/if}</span>{#if c.entry.workspace}<span class="ask-ws">{c.entry.workspace}</span>{/if}<span class="sp"></span>{#if data.bot(c.entry.bot)}<button class="xs ghost" data-inbox-open aria-label={ibConv(c) && c.entry.chat ? t('ib.openConvIn', { bot: c.name || data.bot(c.entry.bot)?.name || '', conv: ibConv(c) }) : t('ib.openConvOf', { bot: c.name || data.bot(c.entry.bot)?.name || '' })} onclick={() => openIb(c)}>{t('ib.openConv')} <Icon name="arrowUR" size="s" /></button>{/if}</div>{/snippet}
            </BotInboxCard>
          {/each}
          {#if undelivered.length > IB_SHOWN}<button type="button" class="sm ghost ib-more" data-inbox-more aria-expanded={ibAll} aria-label={ibAll ? undefined : t('ib.moreOf', { n: undelivered.length - IB_SHOWN })} onclick={ibFold}><Icon name="chevD" size="s" /> {ibAll ? t('ib.less') : t('ib.more', { n: undelivered.length - IB_SHOWN })}</button>{/if}
          </div>
          <div class="ib-live" bind:this={ibLive}>
            <div class="live-slot" role="status" data-inbox-group-said>{#if ibSaid && !ibSaid.bad}<p class="ib-said" tabindex="-1" title={ibSaid.title}>{ibSaid.text}</p>{/if}</div>
            <div class="live-slot" role="alert" data-inbox-group-refused>{#if ibSaid?.bad}<p class="ib-said bad" tabindex="-1">{ibSaid.text}</p>{/if}</div>
          </div>
          {#if !filt(list.waiting).length && !asks.length && !left.length && !roomCards.length && !flowCards.length && !budgetCards.length && !undelivered.length && !ibSaid && !srvCards.length && !memCards.some(c => !hidden[c.key]) && !longCards.some(c => !hidden[c.key])}<div class="empty card-s"><span class="ic"><Icon name="checkc" size="l" /></span><b>{t('inbox.none')}</b><span>{t('inbox.noneHint')}</span></div>{/if}
        </div>
        <div class="col done-col">
          <div class="h-sec">{t('inbox.doneTitle')}</div>
          {#each filt(list.failed) as it (it.session.id)}
            {@const cut = cutOff(it.session)}
            <div class="item card-s failed">{@render chatHead(it, 'failed', t(cut ? 'turn.failed' : 'inbox.failed'), () => ui.goto({ project: it.project, kind: 'session', id: it.session.id }))}
              {#if cut}<div class="what" style="color: var(--bad-text)"><Icon name="alert" size="s" /> <span class="said">{t('inbox.cut')}</span></div>
              {:else if it.session.last_text}<div class="what" style="color: var(--bad-text)"><Icon name="alert" size="s" /> <span class="said">{it.session.last_text}</span></div>{/if}
              {#if !cut && runnable(it.session)}<div class="acts"><button onclick={() => actions.resume({ project: it.project, kind: 'session', id: it.session.id })}><Icon name="play" size="s" /> {t('inbox.resume')}</button></div>{/if}</div>
          {/each}
          {#each filt(list.done) as it (it.session.id)}
            <div class="item card-s done">{@render chatHead(it, 'ok', '', () => ui.goto({ project: it.project, kind: 'session', id: it.session.id }))}
              <div class="what"><Icon name="checkc" size="s" /> <span class="ell" style="white-space: normal"><Md rich={false} text={it.session.last_text ?? ""} inline names={null} /></span> <span class="chip num" title={costHint(it.session) || undefined} data-cost>{costText(it.session.usage)}</span></div></div>
          {/each}
          {#if !filt(list.failed).length && !filt(list.done).length}<div class="muted sm" style="padding: 8px">—</div>{/if}
        </div>
      </div>
    {:else if !data.inboxError}<div class="muted sm" role="status">{t('common.loading')}</div>{/if}
  </div>
</main>

<style>
  /* a bot's question: the task it is about and the workspace, over the question itself */
  .ask-task { min-width: 0; overflow-wrap: anywhere; }
  .ask-ws { flex: none; padding: 0 7px; border-radius: 999px; border: 1px solid var(--line-2); font-size: 11.5px; line-height: 18px; color: var(--fg-2); }
  /* with nothing to say, the live region takes no line and no gap of the card */
  .ask-body { display: flex; flex-direction: column; gap: 8px; min-width: 0; }
  .said { margin: 0; } .said:empty { margin-bottom: -8px; }
  .ask-card:focus { outline: none; } .ask-card:focus-visible { box-shadow: 0 0 0 2px rgb(var(--accent-rgb) / .6); }
  .h-sec:focus { outline: none; }
  /* a finger, or a window as narrow as a phone (the one rule of the presses of the tasks and the questions) */
  @media (any-pointer: coarse), (max-width: 599px) { .ask-card :global([data-ask-open]), .budget-card :global([data-budget-open]) { min-height: 44px; } }
  /* "not delivered" of the host's inbox: its heading, its cards' heads as a question's, what a press came to */
  .ib-head { margin-top: 4px; }
  :global(.inbox .ibc.ibc-card) { margin-bottom: 8px; }
  .ib-group { display: flex; flex-direction: column; min-width: 0; }
  .ib-more { align-self: flex-start; margin-bottom: 8px; color: var(--fg-2); }
  .ib-more[aria-expanded="true"] :global(svg) { transform: rotate(180deg); }
  :global(.inbox .ibc .who) { display: flex; align-items: center; gap: 6px; min-width: 0; flex-wrap: wrap; }
  /* (a conversation's title is the workspace's word, up to 120 characters: it stays beside the bot's picture, two lines at most,
     whole in its title) */
  :global(.inbox .ibc .who .ask-task) { max-width: calc(100% - 26px); display: -webkit-box; -webkit-box-orient: vertical; -webkit-line-clamp: 2; line-clamp: 2; overflow: hidden; }
  .ib-said { margin: 0 0 8px; padding: 6px 9px; border-radius: var(--r-1); background: var(--bg-3); font-size: 12.5px; color: var(--fg-1); overflow-wrap: anywhere; }
  .ib-said:focus { outline: none; } .ib-said:focus-visible { box-shadow: 0 0 0 2px rgb(var(--accent-rgb) / .6); }
  .ib-said.bad { color: var(--bad); background: var(--bad-soft); }
  :global(:root[data-scheme="classic"][data-theme="light"]) .ib-said.bad { color: #b22e2e; }
  @media (any-pointer: coarse), (max-width: 599px) { :global(.inbox .ibc [data-inbox-open]), .ib-more { min-height: 44px; } }
  /* a trouble of the server: names of datasets, builds and an engine's error are words of any length; one that has passed asks for nothing */
  .srv { overflow-wrap: anywhere; } .srv.over::before { background: var(--fg-3); }
  /* a conversation whose budget holds the bot's events: it waits for the owner — the warning's mark */
  .budget-card .what > :global(svg) { flex: none; color: var(--warn-text, var(--warn)); }
</style>
