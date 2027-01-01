<script lang="ts">
  // The "Workplaces" section: a panel with the workspace tree, the card canvas (Code) or one session (Thread), the
  // inspector.
  import { ui, data, actions, key, same, titleOf, agentOf, dotOf, statusText, shortModel, money, costText, costHint, ago, phone, modeLabel, live, stopLabel, activity, TREE_LIMIT, accountMenu, ENGINES, engineIcon, botStateText, runnable, asleep, fineRowsFor, type Ref, hasTui } from '../state.svelte';
  import BotAvatar from '../BotAvatar.svelte';
  import { talk } from '../talk.svelte';
  import { liveIds } from '../botThreads';
  import { dnd } from '../dnd.svelte';
  import { menu } from '../menu.svelte';
  import { notify } from '../notify.svelte';
  import { t, tn } from '../i18n';
  import Mark from '../Mark.svelte';
  import Icon from '../Icon.svelte';
  import Card from './Card.svelte';
  import CanvasBy from './CanvasBy.svelte';
  import Boards from './Boards.svelte';
  import Sidebar from './Sidebar.svelte';
  import SessionPane from '../SessionPane.svelte';
  import WakeSwitch from '../WakeSwitch.svelte';
  /** Worktree name from the session cwd: the "⎇ name" chip in the tree. */
  const wtOf = (r: Ref) => (r.kind === 'session' ? ((data.infoOf(r)?.cwd ?? '').match(/\/\.worktrees\/([^/]+)/)?.[1] ?? '') : '');
  import { agents, download, downloadUrl, fileName, type SessionInfo, type PtyInfo, type SearchResult, type SearchHit } from '../api';
  import { toast } from '../toast.svelte';
  import { calls } from '../botCalls.svelte';
  import { chatKey, marks, Unread } from '../readMarks.svelte';
  import Unseen from '../Unseen.svelte';
  import { tick, untrack } from 'svelte';
  import { memTip } from '../memory';
  import { clock } from '../subagents';
  import { stepOfChat } from '../flowsLite';
  import { roomOfChat } from '../roomsLite';
  let { onpalette }: { onpalette: () => void } = $props();
  // under a conversation — the subagents that work right now, one line each: who and for how long, whichever way they were started
  // (left in the background, or the turn waits for them: the adapter lists both). The ones that are over are in the feed. A line opens
  // the conversation and that subagent's own feed. (An adapter from before lists a subagent's own commands too: only what it calls an
  // agent is shown, and nothing a subagent owns.)
  const DONE = new Set(['completed', 'failed', 'killed', 'stopped', 'cancelled', 'error']);
  function kidsOf(r: Ref) {
    if (r.kind !== 'session') return [];
    const s = data.infoOf(r) as SessionInfo | null; if (!s?.alive) return [];
    return (s.tasks ?? []).filter(k => (k.task_type === 'local_agent' || k.task_type === 'agent') && k.owned_by_subagent !== true && !k.parent_task_id && !DONE.has(k.status ?? ''));
  }
  function openKid(r: Ref, call: string | null | undefined) { ui.open(r); if (r.kind === 'session' && call) ui.openAgent = { id: r.id, call }; }
  const kidsLive = $derived(data.sessions().some(s => s.alive && (s.tasks ?? []).some(k => k.task_type === 'local_agent' || k.task_type === 'agent')));
  let kidNow = $state(Date.now());
  $effect(() => { if (!kidsLive) return; kidNow = Date.now(); const h = setInterval(() => (kidNow = Date.now()), 1000); return () => clearInterval(h); });
  const q = $derived(ui.q.trim().toLowerCase());
  // message search: from three characters, 400 ms after the last one — the service's /search (agentd of all running workspaces + simple chats)
  let hits = $state<SearchResult | null>(null); let searching = $state(false); let searchError = $state(''); let searchRetry = $state(0); let searchSeq = 0;
  $effect(() => {
    const text = ui.q.trim(); const seq = ++searchSeq; void searchRetry;
    if (text.length < 3) { hits = null; searching = false; searchError = ''; return; }
    searching = true; searchError = '';
    const h = setTimeout(async () => {
      try { const r = await agents.search(text); if (seq !== searchSeq) return; hits = r; await tick(); document.querySelector('.panel .p-body')?.scrollTo({ top: 0 }); }
      catch (e) { if (seq === searchSeq) searchError = msgOf(e); }
      finally { if (seq === searchSeq) searching = false; }
    }, 400);
    return () => clearTimeout(h);
  });
  /** Snippet with the query words highlighted — in segments, without @html (the odd parts of a split by group are
   *  the matches). */
  function marked(snippet: string, words: string[]): { t: string; hit: boolean }[] {
    if (!words.length) return [{ t: snippet, hit: false }];
    const escaped = words.map((w) => w.replace(/[.*+?^${}()|[\]\\]/g, '\\$&').replace(/\u0435/g, '[\u0435\u0451]'));
    const re = new RegExp('(' + escaped.join('|') + ')', 'giu');
    return snippet.split(re).map((t, i) => ({ t, hit: i % 2 === 1 })).filter((x) => x.t !== '');
  }
  function openHit(h: SearchHit) {
    // (words said in a room — the room; its id may be of one deleted meanwhile, the section of bots says so) (a hit of
    // its feed says which line: the room opens there)
    if (h.room) { ui.openRoom(h.room, h.n ? { n: h.n } : undefined); return; }
    if (h.kind === 'session' && h.project) { ui.focusSeq = h.seq ? { id: h.id, seq: h.seq } : null; ui.open({ project: h.project, kind: 'session', id: h.id }); ui.view = 'thread'; }
    else { ui.focusMid = h.mid ? { chat: h.id, mid: h.mid } : null; ui.setChatEngine('simple'); ui.selectChat(h.id); ui.section = 'chat'; ui.popen = false; }
  }
  async function exportRef(r: Ref, fmt: 'md' | 'json') {
    const name = fileName(titleOf(r), fmt);
    try { await download(downloadUrl.session(r.project, r.id, fmt), name); toast(t('toast.downloaded', { name })); } catch (e) { toast(t('toast.downloadFail', { msg: msgOf(e) }), 'bad'); }
  }
  const msgOf = (e: unknown) => (e instanceof Error ? e.message : String(e));
  /** the chats of a workspace that are rows of the tree and are counted there: not those of the steps of workflows — they are opened from their step, and a request
   *  of one stands in "Inbox" (`data.waiting` has them all) — nor a bot's place in a room: it is opened from the room. The workers it has started are rows, as those
   *  of any chat of a bot */
  const chatsOf = (p: { sessions: SessionInfo[] }) => p.sessions.filter(s => !stepOfChat(s) && roomOfChat(s) === null);
  // how many answers of a row the owner has not seen; "new" — the rows, and the lines of the bots, that have some
  const newIn = (r: Ref): number => (r.kind === 'session' ? marks.n(chatKey(r.project, r.id)) : 0);
  const unread = new Unread();
  $effect(() => { if (ui.filter === 'new') unread.hold([...marks.work, ...data.bots.filter(b => marks.ofBot(b) > 0).map(b => b.id)]); else unread.drop(); });
  /** the dot of a chat at rest: a number stands in its place; any other says what the chat is doing, and stays beside it */
  const rests = (dot: string) => dot === '' || dot === 'ok';
  const shown = $derived(data.projects.filter(p => ui.filter === 'all' || (ui.filter === 'new' ? chatsOf(p).some(s => unread.has(chatKey(p.name, s.id))) || data.bots.some(b => b.workspace === p.name && unread.has(b.id)) : p.status === 'running' && (ui.filter === 'live' ? chatsOf(p).some(live) || p.ptys.some(x => x.alive) : chatsOf(p).some(s => s.status === 'waiting')))));
  const grouped = $derived(new Set(Object.values(ui.groups).flat()));
  //  a named group of the canvas stands on the grid's 6-px rows as high as it is — measured, as a collapsed card is
  let groupH = $state<Record<string, number>>({});
  const cur = $derived(data.infoOf(ui.sel));
  /** Workspace bots: one line per bot under its workspace; the living conversations of a bot — its common chat and the ones
   *  the owner opened next to it (its record names them) — are not rows of the tree (they live in the section of bots),
   *  its workers stay among the conversations with the bot's avatar. A conversation the owner closed and an older chat
   *  left by "start the chat anew" are rows with the avatar; a chat of a deleted bot — a plain row: otherwise such a
   *  conversation would be visible nowhere. */
  const botsOf = (ws: string) => data.bots.filter(b => b.workspace === ws && (!q || b.name.toLowerCase().includes(q)) && (ui.filter !== 'new' || unread.has(b.id)));
  /** `workspace:bot:session` of every living conversation: a bot's conversations are in its own workspace only */
  const hiddenChats = $derived(new Set(data.bots.flatMap(b => [...liveIds(b)].map(id => `${b.workspace}:${b.id}:${id}`))));
  function items(p: { name: string; sessions: SessionInfo[]; ptys: PtyInfo[] }): Ref[] {
    // live ones first, then by last activity (conversations from disk come with their own time)
    const sessions = chatsOf(p).filter(s => !(s.bot?.kind === 'chat' && hiddenChats.has(`${p.name}:${s.bot.id}:${s.id}`))).sort((a, b) => Number(live(b)) - Number(live(a)) || activity(b) - activity(a));
    const list: Ref[] = [...sessions.map(s => ({ project: p.name, kind: 'session' as const, id: s.id })), ...p.ptys.filter(x => !x.session).map(x => ({ project: p.name, kind: 'pty' as const, id: x.id }))];
    return list.filter(r => (!q || titleOf(r).toLowerCase().includes(q)) && (ui.filter !== 'new' || unread.has(chatKey(r.project, r.id))));
  }
  function sub(r: Ref): string {
    const i = data.infoOf(r); if (!i) return '';
    if (r.kind === 'pty') { const p = i as PtyInfo; return `${p.clients ? tn('st.viewers', p.clients) : t('st.idle')} · ${ago(p.created_at)}`; }
    const s = i as SessionInfo; return `${statusText(s)} · ${shortModel(s.model) || agentOf(r)} · ${costText(s.usage)} · ${ago(activity(s))}`;
  }
  // workspace engines (agentd engines.rs): Claude Code and Codex are always there, pi, Antigravity and Oh My Pi — if installed;
  // otherwise an "install" item
  $effect(() => { for (const p of data.running) if (!data.engines[p.name]) data.loadEngines(p.name); });
  // the bots' lines say what of the host's inbox waits or did not go ("… · queued 2 · not delivered 1"): their records are read once, then
  // at their signals — only with a service that has the inbox
  $effect(() => { const on = data.hasInbox(); const list = data.bots; if (on) return untrack(() => data.showBotInbox(list.map(b => b.id))); });
  /** the workspace has a bot: the switch "wake on a message" is said only there */
  const hasBots = (project: string): boolean => data.bots.some(b => b.workspace === project);
  /** "Wake on a message" from the menu of a running workspace — the same switch as in a bot's form and over a stopped one */
  async function flipWake(project: string) {
    const w = data.wakeOf(project); if (!w) return;
    try { const r = await agents.wakeSet(project, !w.on); data.putWake(project, r?.wake); toast(t(!w.on ? 'wake.setOn' : 'wake.setOff', { ws: project })); }
    catch (e) { toast(msgOf(e), 'bad'); }
  }
  // the "New conversation" shortcut: the "+" menu of the first running workspace as soon as the tree
  // is loaded
  $effect(() => {
    if (!ui.wantNew || !data.ws) return;
    const first = data.running.find(p => p.reachable) ?? data.running[0]; if (!first) return;
    ui.wantNew = false;
    tick().then(() => { const btn = document.querySelector(`.panel .ws:has(.wname) button[aria-label*="${first.name}"]`) as HTMLElement | null; if (btn) newMenu(btn, first.name); });
  });
  function newMenu(el: HTMLElement, project: string) {
    const chatLabel = (e: { id: string; title: string }) => (e.id === 'claude' ? t('menu.chatClaude') : e.id === 'codex' ? t('menu.chatCodex') : t('menu.chatWith', { name: e.title }));
    const tuiLabel = (e: { id: string; title: string }) => (e.id === 'claude' ? t('menu.tuiClaude') : e.id === 'codex' ? t('menu.tuiCodex') : t('menu.tuiWith', { name: e.title }));
    const build = () => {
      const engines = data.engines[project] ?? ENGINES.map(e => ({ ...e, installed: e.id === 'claude' || e.id === 'codex', missing: [], protocol: 'acp' as const, bin: e.id, npm: [], login_hint: '' }));
      return [
        { header: true, label: `${t('menu.newIn')} ${project}` },
        ...engines.map(e => (e.installed ? { avatar: e.icon, label: chatLabel(e), hint: e.version ?? undefined, on: () => actions.createSession(project, e.id) } : { avatar: e.icon, label: t('menu.installEngine', { name: e.title }), hint: e.npm?.join(' ') || undefined, on: () => actions.installEngine(project, e.id) })),
        { sep: true },
        { avatar: 'shell', label: t('menu.shell'), on: () => actions.createPty(project, 'shell') },
        // (an engine with no terminal interface of its own — DeepSeek Harness — has no such item)
        ...engines.filter(e => e.installed && e.tui !== false && hasTui(e.id)).map(e => ({ avatar: e.icon, label: tuiLabel(e), on: () => actions.createPty(project, e.id) })),
        ...(data.project(project)?.apps.some(a => a.slug === 'code-server') ? [{ sep: true }, { icon: 'ext', label: t('menu.ide'), on: () => actions.ide(project) }] : []),
        // notification channels of the whole workspace — offered once there is a channel to bind
        ...(notify.channels.length ? [{ sep: true }, { icon: 'bell', label: t('ntf.menuWorkspace'), checked: notify.bindings.some(b => b.scope === 'workspace' && b.project === project), on: () => notify.open({ scope: 'workspace', project, title: project }) }] : []),
        // the host's wake of the workspace for the owner's word: a setting of the workspace, applied at once
        ...(data.wakes() && data.wakeOf(project) && hasBots(project) ? [{ sep: true }, { icon: 'moon', label: t('wake.switch'), checked: !!data.wakeOf(project)?.on, on: () => flipWake(project) }] : []),
      ];
    };
    menu.show(el, build());
    // the catalog is re-read on every open (the agentd cache is 5 min, the install stamp invalidates it): if
    // something was installed from another tab or the phone, the menu redraws on the fly — "Install…" → "Chat with
    // …"
    const key = (list?: { id: string; installed: boolean; version?: string | null }[]) => JSON.stringify((list ?? []).map(e => [e.id, e.installed, e.version ?? '']));
    const before = key(data.engines[project]);
    // something is not installed → ask agentd to detect anew (its cache is 5 min; a manual install on a server leaves no stamp)
    void data.loadEngines(project, true, (data.engines[project] ?? []).some(e => !e.installed)).then(() => { if (menu.open && menu.anchor === el && key(data.engines[project]) !== before) menu.show(el, build()); });
  }
  function headerMenu(el: HTMLElement) {
    const run = data.running; if (!run.length) return;
    menu.show(el, run.map(p => ({ avatar: 'claude', label: `${t('menu.chatClaude')} · ${p.name}`, on: () => actions.createSession(p.name, 'claude') })));
  }
  function sessionMenu(el: HTMLElement, r: Ref) {
    const i = data.infoOf(r); const dead = !live(i);
    // (a bot's place in a room is read here and nothing more)
    if (r.kind === 'session' && data.roomOf(r.project, r.id) !== null) { menu.show(el, [{ icon: 'download', label: t('sess.menu.exportMd'), on: () => exportRef(r, 'md') }, { icon: 'download', label: t('sess.menu.exportJson'), on: () => exportRef(r, 'json') }]); return; }
    menu.show(el, [
      { icon: 'max', label: t('sess.menu.expand'), on: () => ui.expand(r) },
      ...(r.kind === 'session' ? [{ icon: 'edit', label: t('sess.menu.rename'), on: () => actions.rename(r) }, ...marks.menuOf(r.project, i as SessionInfo | null)] : []),
      ...(r.kind === 'session' ? [{ icon: 'bell', label: t('ntf.menuSession'), checked: notify.forSession(r.project, r.id).length > 0, on: () => notify.open({ scope: 'session', project: r.project, session: r.id, title: titleOf(r) }) }] : []),
      { icon: 'globe', label: t('browser.menuPreview'), checked: !!data.browserOf(r.project).preview, on: () => actions.togglePreview(r.project) },
      { icon: 'monitor', label: t('abrowser.menu'), checked: !!data.browserOf(r.project).agent, on: () => actions.toggleAgentBrowser(r.project) },
      // a retired engine's conversation is read only: no resume, no fork (and no account: accountMenu); a bot's conversation
      // asleep is woken by the owner's message itself — nothing to resume
      ...(r.kind === 'session' && dead && runnable(i) && !asleep(i) ? [{ icon: 'play', label: t('sess.menu.resume'), on: () => actions.resume(r) }] : []),
      ...(r.kind === 'session' && runnable(i) ? [{ icon: 'git', label: t('sess.menu.fork'), on: () => actions.fork(r) }] : []),
      ...(r.kind === 'session' ? [{ icon: 'download', label: t('sess.menu.exportMd'), on: () => exportRef(r, 'md') }, { icon: 'download', label: t('sess.menu.exportJson'), on: () => exportRef(r, 'json') }] : []),
      { icon: dead ? 'trash' : 'square', label: stopLabel(i, true), danger: dead, on: () => actions.stopOrRemove(r) },
      ...(!dead ? [{ icon: 'trash', label: t('sess.menu.deleteLive'), danger: true, on: () => actions.deleteSession(r) }] : []),
      ...accountMenu(r),
      ...(ui.onCanvas(r) ? [{ sep: true }, { icon: 'x', label: t('sess.menu.remove'), on: () => ui.removeCard(r) }] : []),
    ]);
  }
  function dropOnCanvas(e: DragEvent) {
    e.preventDefault(); const r = dnd.ref; dnd.ref = null; (e.currentTarget as HTMLElement).classList.remove('drop-target'); if (!r) return;
    if (!ui.onCanvas(r)) ui.addCard(r); else ui.reorder(key(r), null);
  }
</script>

<aside class="panel">
  <div class="p-head"><h2>{t('sec.work')}</h2>{#if marks.tree.length}<button class="read-all" data-read-all onclick={() => marks.readAll(marks.tree)}>{t('rd.all')}</button>{/if}<button class="icon sm ghost" aria-label={t('panel.new')} aria-haspopup="menu" data-tip={t('panel.new')} disabled={!data.running.length} onclick={(e) => { e.stopPropagation(); headerMenu(e.currentTarget as HTMLElement); }}><Icon name="plus" /></button></div>
  <div class="p-tools">
    <div class="search"><Icon name="search" size="s" /><input class="sm" type="search" aria-label={t('panel.search')} placeholder={t('panel.search')} bind:value={ui.q} /></div>
    <div class="filters">{#each [['all', t('panel.all')], ...(marks.tree.length || ui.filter === 'new' ? [['new', [t('rd.filter'), marks.tree.length || ''].join(' ').trim()]] : []), ['live', t('panel.live')], ['wait', t('panel.wait')]] as [k, l] (k)}<button class:active={ui.filter === k} aria-pressed={ui.filter === k} data-filter={k} onclick={() => (ui.filter = k as 'all' | 'new' | 'live' | 'wait')}>{l}</button>{/each}</div>
  </div>
  <div class="p-body">
    {#if data.wsError && !data.ws}<div class="err" style="padding: 8px">{data.wsError}</div>{/if}
    {#if hits || searching || searchError}
      <div class="hits">
        <div class="hh muted xs" role="status">{#if searching}<span class="spin"></span><span>{t('cx.searching')}</span>{:else if hits}{t('search.inMessages', { n: hits.total })}{/if}</div>
        {#if searchError}<div class="search-error" role="alert"><span>{t('cx.searchFailed')} {searchError}</span><button class="sm" disabled={searching} onclick={() => searchRetry++}>{t('common.retry')}</button></div>{/if}
        {#if hits && (hits.q !== ui.q.trim() || searchError)}<p class="search-stale muted xs">{t('cx.searchPrevious', { query: hits.q })}</p>{/if}
        {#if hits && !hits.hits.length && !searching && !searchError}<div class="muted xs" style="padding: 2px 8px 6px">{t('search.none')}</div>{/if}
        {#each hits?.hits ?? [] as h (h.kind + h.id)}
          <button class="hit" data-kind={h.kind} data-id={h.id} data-room={h.room || undefined} onclick={() => openHit(h)}>
            <span class="av {h.kind === 'chat' ? 'simple' : h.room ? '' : (h.agent ?? 'claude')}"><Icon name={h.kind === 'chat' ? 'zap' : h.room ? 'room' : engineIcon(h.agent ?? 'claude')} size="s" /></span>
            <span class="hb">
              <span class="ht"><span class="ell">{h.title}</span><span class="muted xs"> · {h.kind === 'chat' ? t('search.simpleChat') : h.room ? `${t('rm.kind')} · ${h.project}` : h.project} · {ago(Math.floor(h.ts / 1000))}</span>{#if h.count > 1}<span class="muted xs"> {t('search.more', { n: h.count - 1 })}</span>{/if}</span>
              <span class="hs xs">{#each marked(h.snippet, hits?.words ?? []) as seg, i (i)}{#if seg.hit}<mark>{seg.t}</mark>{:else}{seg.t}{/if}{/each}</span>
            </span>
          </button>
        {/each}
        {#if hits?.stopped.length}<div class="muted xs" style="padding: 2px 8px 6px">{t('search.stopped', { list: hits.stopped.join(', ') })}</div>{/if}
      </div>
    {/if}
    {#if data.ws && !data.projects.length}<div class="empty"><b>{t('panel.noProjects')}</b></div>{/if}
    {#each shown as p (p.name)}
      {@const rows = items(p)}
      {@const alive = chatsOf(p).filter(live).length + p.ptys.filter(x => x.alive && !x.session).length}
      {@const wait = chatsOf(p).some(s => s.status === 'waiting')}
      <div class="ws" class:closed={ui.closed[p.name]} class:stopped={p.status !== 'running'} class:host={p.kind === 'host'} data-kind={p.kind ?? 'workspace'}>
        <div class="wrow" role="button" tabindex="0" aria-label={p.name} aria-expanded={!ui.closed[p.name]} onclick={() => (ui.closed[p.name] = !ui.closed[p.name])} onkeydown={(e) => { if (e.target === e.currentTarget && (e.key === 'Enter' || e.key === ' ')) { e.preventDefault(); ui.closed[p.name] = !ui.closed[p.name]; } }}>
          <Icon name="chevD" size="s" />{#if p.kind === 'host'}<span class="hostglyph" title={t('panel.hostHint', { addr: p.addr ?? '' })}><Icon name="server" size="s" /></span>{/if}<span class="wname" title={p.kind === 'host' ? `${t('panel.host')} · ${p.addr ?? ''}${p.description ? ' · ' + p.description : ''}` : (p.description ?? '')}>{p.name}</span>
          {#if wait}<span class="dot waiting"></span>{/if}
          {#if ui.closed[p.name]}{@const n = marks.ofWorkspace(p.name)}{#if n}<Unseen {n} />{/if}{/if}
          {#if p.memory && p.memory.state !== 'ok'}<span class="badge memtag {p.memory.state}" data-mem={p.memory.state} title={memTip(p.memory)}>{p.memory.state === 'stalled' ? t('mem.stalled') : t('mem.tight')}</span>{/if}
          {#if p.status === 'running'}
            {#if !p.reachable}<span class="badge warn" title={t('agents.noAgentd')}>agentd</span>{:else}<span class="count">{alive}</span>{/if}
            <span class="muted xs num">{money(p.cost_today)}</span>
            <button class="icon xs ghost" aria-label={`${t('panel.new')} · ${p.name}`} aria-haspopup="menu" data-tip={t('panel.new')} disabled={!p.reachable} onclick={(e) => { e.stopPropagation(); newMenu(e.currentTarget as HTMLElement, p.name); }}><Icon name="plus" size="s" /></button>
          {:else if p.kind === 'host'}<span class="muted xs" title={p.addr ?? ''}>{p.host_status === 'disabled' ? t('hosts.stDisabled') : p.status === 'pending' ? t('panel.hostPending') : t('panel.hostOffline')}</span>
          {:else}<span class="muted xs">{p.status}</span>{/if}
        </div>
        <!-- a stopped workspace (not a server of the owner's) — whether the host wakes it for the owner's word, and how its wake goes: the
             same switch as in a bot's form (the service names `workspace_wake`); only where there is a bot to write to — the host wakes a
             workspace for a record of a bot's inbox -->
        {#if !ui.closed[p.name] && p.status !== 'running' && p.kind !== 'host' && data.wakes() && hasBots(p.name)}<div class="ws-wake" data-ws-wake={p.name}><WakeSwitch ws={p.name} compact /></div>{/if}
        {#if !ui.closed[p.name]}
          {#each botsOf(p.name) as b (b.id)}
            {@const st = data.botStatus(b)}
            {@const look = st.kind !== 'waiting' && st.kind !== 'stopped' && talk.speaks(b.workspace, [b.chat_session, ...(b.threads ?? []).map((x) => x.session)]) ? 'working' : st.kind}
            {@const bn = marks.ofBot(b)}
            <button class="bot-line" class:fresh={bn > 0} data-bot={b.id} title={t('bots.openBot', { name: b.name })} onclick={() => ui.openBot(b.id)}>
              <BotAvatar avatar={b.avatar} size={20} mark={look} live={st.kind === 'stopped' ? null : b.id} state={look} />
              <b class="bn">{b.name}</b><span class="bs" class:warn={st.kind === 'waiting'}>{botStateText(st)}</span>
              <!-- the bot's calls the owner has not opened yet — a bell and their number -->
              {#if calls.ofBot(b.id)}{@const cn = calls.ofBot(b.id)}<span class="call-mk" data-called={cn} title={t('rq.call.botMark', { n: cn })}><Icon name="bell" size="s" /><span aria-hidden="true">{cn}</span><span class="vh">{t('rq.call.botMark', { n: cn })}</span></span>{/if}
              {#if bn}<Unseen n={bn} />{/if}
              <Icon name="chevronRight" size="s" />
            </button>
          {/each}
          {#each (ui.more[p.name] || q || ui.filter === 'new' ? rows : rows.slice(0, TREE_LIMIT)) as r (key(r))}
            {@const tag = r.kind === 'session' ? (data.infoOf(r) as SessionInfo | null)?.bot ?? null : null}
            {@const byBot = tag ? data.bot(tag.id) : null}
            {@const n = newIn(r)}
            <button class="sess" class:fresh={n > 0} class:active={ui.sel && same(ui.sel, r)} class:exited={!live(data.infoOf(r))} data-id={r.id} draggable="true" ondragstart={(e) => { dnd.ref = r; e.dataTransfer?.setData('text/plain', key(r)); }} onclick={() => ui.open(r)} oncontextmenu={(e) => { e.preventDefault(); sessionMenu(e.currentTarget as HTMLElement, r); }}>
              <span class="av {agentOf(r)}"><Icon name={agentOf(r) === 'shell' ? 'terminal' : agentOf(r)} size="s" /></span>
              <span class="t">{#if r.kind === 'session'}<Mark id={r.id} size={12} /> {/if}{titleOf(r)}</span>{#if wtOf(r)}<span class="wt" title={t('git.inWorktree')}>⎇ {wtOf(r)}</span>{/if}
              <span class="st">{#if byBot}<BotAvatar avatar={byBot.avatar} size={16} cls="by-bot" title={t(tag?.kind === 'chat' ? 'bots.th.formerOf' : 'bots.workerOf', { name: byBot.name })} />{/if}{#if ui.onCanvas(r) && ui.view === 'code'}<span class="muted" title="Code"><Icon name="grid" size="s" /></span>{/if}{#if !n || !rests(dotOf(r))}<span class="dot {dotOf(r)}"></span>{/if}{#if n}<Unseen {n} />{/if}</span>
              <span class="sub">{sub(r)}</span>
            </button>
            {#each kidsOf(r) as k (k.task_id)}
              <button class="sess kid" data-kid={k.tool_use_id ?? k.task_id} title={t('sa.tree.title', { title: titleOf(r) })} onclick={() => openKid(r, k.tool_use_id)}>
                <span class="av"><span class="dot working" role="img" aria-label={t('sa.s.working')}></span></span>
                <span class="t">{k.description || t('sa.unnamed')}</span>
                <span class="st"><span class="tm">{k.started_at ? clock(kidNow - k.started_at) : ''}</span></span>
                <span class="sub">{t('sa.tree.tag')}{#if k.now}{' · '}{k.now}{/if}</span>
              </button>
            {/each}
          {/each}
          {#if rows.length > TREE_LIMIT && !q && ui.filter !== 'new'}{@const n = ui.more[p.name] ? 0 : rows.slice(TREE_LIMIT).reduce((k, r) => k + newIn(r), 0)}<button class="sess-more" onclick={() => (ui.more[p.name] = !ui.more[p.name])}>{ui.more[p.name] ? t('panel.less') : t('panel.more', { n: rows.length - TREE_LIMIT })}{#if n}{' '}<Unseen {n} />{/if}</button>{/if}
        {/if}
      </div>
    {/each}
  </div>
  <div class="p-foot">
    {#if data.ws}<div class="row"><span>{t('panel.today')}</span><span class="sp"></span><b class="num" style="color: var(--fg-1)">{money(data.ws.today.cost_usd)}</b><span>· {tn('agents.turns', data.ws.today.turns)}</span></div>{/if}
    <div class="row"><span class="dot {data.health?.cloudd ? 'ok' : 'failed'}"></span><span>{t('panel.core')} {data.health?.cloudd ? 'ok' : t('api.offline')} · agentd {data.running.filter(p => p.reachable).length}/{data.running.length}{#if data.hubLive}{' '}· <span class="hub-live" title={t('hub.liveHint')}>{t('hub.live')}</span>{/if}</span></div>
  </div>
</aside>

<main class="main">
  <div class="top work-top">
    <button class="icon ghost burger" aria-label={t('work.openWorkspaces')} title={t('work.openWorkspaces')} aria-expanded={ui.popen} onclick={() => (ui.popen = !ui.popen)}><Icon name="menu" /></button>
    <span class="seg"><button class:active={ui.view === 'code'} aria-pressed={ui.view === 'code'} onclick={() => { ui.view = 'code'; if (ui.sel && !ui.onCanvas(ui.sel)) ui.addCard(ui.sel); }}><Icon name="cols" size="s" /> {t('top.code')}</button><button class:active={ui.view === 'thread'} aria-pressed={ui.view === 'thread'} onclick={() => (ui.view = 'thread')}><Icon name="thread" size="s" /> {t('top.thread')}</button></span>
    <span class="sp"></span>
    {#if ui.view === 'code'}
      {#if !ui.isPhone}<CanvasBy />{/if}
      <!-- the number of columns; where the bar is too narrow for it (a narrow column next to the tree and the inspector — Surface
           Duo, a tablet on its side) it is in "⋯" instead of being cut off together with the inspector's button -->
      <span class="muted sm hide-m cols-label">{t('top.cols')}</span>
      <span class="seg hide-m cols-seg">{#each [0, 1, 2, 3] as n (n)}<button class:active={ui.cols === n} style="padding: 0 9px" onclick={() => (ui.cols = n as 0 | 1 | 2 | 3)}>{n || t('top.auto')}</button>{/each}</span>
      <button class="icon sm ghost hide-m cols-more" aria-label={`${t('sec.more')} · ${t('top.cols')}`} title={t('top.cols')} aria-haspopup="menu" onclick={(e) => { e.stopPropagation(); menu.show(e.currentTarget as HTMLElement, [{ header: true, label: t('top.cols') }, ...([0, 1, 2, 3] as const).map(n => ({ label: n ? String(n) : t('top.auto'), checked: ui.cols === n, on: () => (ui.cols = n) }))]); }}><Icon name="more" /></button>
    {:else if ui.sel && !(ui.sel.kind === 'session' && data.roomOf(ui.sel.project, ui.sel.id) !== null)}
      <button class="sm ghost to-canvas" aria-label={t('top.toCanvas')} onclick={() => ui.toCanvas(ui.sel!)}><Icon name="grid" size="s" /> <span class="hide-m">{t('top.toCanvas')}</span></button>
    {/if}
    <button class="icon sm ghost" class:active={ui.inspector} data-tip={t('top.inspector')} title={t('top.inspector')} aria-label={t('top.inspector')} aria-expanded={ui.inspector} onclick={() => (ui.inspector = !ui.inspector)}><Icon name="panel" /></button>
  </div>
  <div class="content work-content">
    {#if !data.ws}
      {#if data.wsError}
        <div class="empty load-state" role="alert">
          <span class="ic"><Icon name="alert" size="l" /></span>
          <b>{t('work.loadFailed')}</b><span class="load-detail">{data.wsError}</span>
          <button class="primary retry" disabled={data.wsLoading} onclick={() => data.loadWs()}><Icon name="refresh" size="s" /> {data.wsLoading ? t('common.loading') : t('common.retry')}</button>
        </div>
      {:else}
        <div class="empty load-state" role="status"><span class="spin"></span><span>{t('common.loading')}</span></div>
      {/if}
    {:else}
      {#if data.wsError}
        <div class="load-warning" class:ws-offline={!!data.wsOffline} role="status">
          <Icon name="alert" size="s" /><span>{data.wsOffline ? t('work.offlineTree', { when: new Date(data.wsOffline).toLocaleTimeString([], { hour: '2-digit', minute: '2-digit' }) }) : t('work.stale')}</span>
          <button class="sm retry" disabled={data.wsLoading} onclick={() => data.loadWs()}><Icon name="refresh" size="s" /> {data.wsLoading ? t('common.loading') : t('common.retry')}</button>
        </div>
      {/if}
    {#if ui.view === 'code' && ui.isPhone}<CanvasBy row />{/if}
    {#if ui.view === 'code' && ui.canvasBy !== 'own'}
      <!-- "By status", "By workspace": the same cards in groups; "Manual" is the canvas below, as it was -->
      <Boards />
    {:else if ui.view === 'code'}
      <div class="canvas c{ui.cols}" role="list" ondragover={(e) => { if (dnd.ref) { e.preventDefault(); (e.currentTarget as HTMLElement).classList.add('drop-target'); } }} ondragleave={(e) => (e.currentTarget as HTMLElement).classList.remove('drop-target')} ondrop={dropOnCanvas}>
        {#each Object.entries(ui.groups) as [name, ids] (name)}
          {@const inG = ui.cards.filter(c => ids.includes(key(c)))}
          {#if inG.length}
            <div class="group" bind:offsetHeight={groupH[name]} style:grid-row={`span ${fineRowsFor(groupH[name] ?? 0)}`}><div class="g-head"><Icon name="layers" size="s" /><b>{name}</b><span class="muted">· {inG.length}</span></div>{#each inG as c (key(c))}<Card card={c} />{/each}</div>
          {/if}
        {/each}
        {#each ui.cards.filter(c => !grouped.has(key(c))) as c (key(c))}<Card card={c} />{/each}
        {#if !ui.cards.length}<div class="empty" style="grid-column: 1 / -1"><span class="ic"><Icon name="grid" size="l" /></span><b>{t('canvas.empty')}</b><span>{t('canvas.emptyHint')}</span></div>{/if}
      </div>
    {:else if ui.sel && cur}
      {@const s = cur as SessionInfo}
      {@const told = ui.sel.kind === 'session' ? notify.forSession(ui.sel.project, ui.sel.id).map(b => notify.words(b)).join('; ') : ''}
      {@const step = ui.sel.kind === 'session' ? stepOfChat(s) : null}
      {@const place = ui.sel.kind === 'session' ? data.roomOf(ui.sel.project, ui.sel.id) : null}
      <div class="thread">
        <div class="t-head">
          <span class="av {agentOf(ui.sel)} lg"><Icon name={agentOf(ui.sel) === 'shell' ? 'terminal' : agentOf(ui.sel)} /></span>
          <div class="t-mid"><div class="thread-heading"><h2 class="ell" title={titleOf(ui.sel)}>{#if ui.sel.kind === 'session'}<Mark id={ui.sel.id} /> {/if}{titleOf(ui.sel)}</h2><div class="muted sm ell thread-summary" title={`${ui.sel.project} · ${ui.sel.kind === 'session' ? statusText(s) : t('menu.shell')}`}>{ui.sel.project}<span class="thread-detail">{' '}· {cur.cwd}</span> · {ui.sel.kind === 'session' ? statusText(s) : t('menu.shell')}{#if cur.created_at}<span class="thread-detail">{' '}· {t('thread.created')} {ago(cur.created_at)}</span>{/if}{#if told}<span class="thread-detail thread-notify" title={t('ntf.chip', { list: told })}>{' '}· 🔔 {told}</span>{/if}</div></div>{#if ui.sel.kind === 'session'}<div class="meta">{#if s.model}<span class="chip mono"><Icon name="cpu" size="s" /> {s.model}</span>{/if}<span class="chip"><Icon name="shield" size="s" /> {modeLabel(s.permission_mode || (s.agent === 'codex' ? 'on-request' : 'default'))}</span><span class="chip num" title={costHint(s) || undefined} data-cost>{costText(s.usage)}</span></div>{/if}</div>
          <!-- the chat of a step of a workflow: back to the step, on every screen — a phone has the mark alone -->
          {#if step}<button class="sm thread-flow" data-flow-step title={t('fl.toStep')} aria-label={t('fl.toStep')} onclick={() => ui.openFlow(step)}><Icon name="fork" size="s" /><span class="tf-w">{t('fl.toStep')}</span></button>{/if}
          <!-- a bot's place in a room: to the room -->
          {#if place}<button class="sm thread-flow" data-to-room={place} title={t('rm.open')} aria-label={t('rm.open')} onclick={() => ui.openRoom(place)}><Icon name="room" size="s" /><span class="tf-w">{t('rm.open')}</span></button>{/if}
          {#if data.project(ui.sel.project)?.apps.some(a => a.slug === 'code-server')}<button class="sm hide-m thread-action" onclick={() => actions.ide(ui.sel!.project)}>code-server <Icon name="ext" size="s" /></button>{/if}
          {#if ui.sel.kind === 'session' && !live(cur) && runnable(cur) && !asleep(cur) && place === null}<button class="sm primary thread-action" onclick={() => actions.resume(ui.sel!)}>{t('thread.resume')}</button>{/if}
          {#if place === null}<button class="sm thread-action {live(cur) ? 'danger' : 'ghost'}" onclick={() => actions.stopOrRemove(ui.sel!)}>{stopLabel(cur)}</button>{/if}
          <button class="icon sm ghost thread-menu" class:ntf-on={!!told} title={told ? `${t('sec.more')} · ${t('ntf.chip', { list: told })}` : t('sec.more')} aria-label={t('sec.more')} aria-haspopup="menu" onclick={(e) => { e.stopPropagation(); sessionMenu(e.currentTarget as HTMLElement, ui.sel!); }}><Icon name="more" /></button>
        </div>
        <div class="t-body">{#key key(ui.sel)}<SessionPane project={ui.sel.project} id={ui.sel.id} kind={ui.sel.kind} cwd={cur.cwd} onchange={() => { if (!data.hubLive) data.loadWs(); }} />{/key}</div>
      </div>
    {:else}
      <div class="empty"><span class="ic"><Icon name="thread" size="l" /></span><b>{t('thread.pick')}</b><span>{t('thread.pickHint')}</span><button class="primary only-p open-workspaces" onclick={() => (ui.popen = true)}><Icon name="grid" size="s" /> {t('work.openWorkspaces')}</button><button class="sm" style="margin-top: 8px" onclick={onpalette}><Icon name="search" size="s" /> {t('top.palette').split(' · ')[0]}</button></div>
    {/if}
    {/if}
  </div>
</main>

<div class="insp-scrim" onclick={() => (ui.inspector = false)} role="presentation"></div>
<aside class="inspector"><Sidebar /></aside>

<style>
  .search-error { display: flex; align-items: center; gap: 8px; flex-wrap: wrap; padding: 8px 10px; color: var(--bad); font-size: 12px; }
  .search-error > span { flex: 1 1 180px; overflow-wrap: anywhere; }
  .search-stale { padding: 2px 10px 6px; overflow-wrap: anywhere; margin: 0; }
  .work-content { display: flex; flex-direction: column; }
  .work-content > .canvas { flex-shrink: 0; }
  .work-content > .thread { flex: 1; height: auto; }
  .load-state { flex: 1; align-content: center; }
  .load-detail { max-width: 560px; overflow-wrap: anywhere; }
  .load-warning { flex-shrink: 0; display: flex; align-items: center; gap: 10px; margin-bottom: 12px; padding: 10px 12px; border: 1px solid var(--warn); border-radius: var(--r-2); color: var(--fg-2); background: var(--bg-2); font-size: 12px; }
  .load-warning > span { flex: 1; min-width: 0; }
  .load-warning :global(.i) { flex-shrink: 0; }
  .retry { flex-shrink: 0; }
  /* The top bar is a container: in the canvas the choice of columns gives way to "⋯" where the bar is narrower than what it needs (with a mouse 452 px: Code |
     Thread, "columns", auto 1 2 3, the inspector; under a finger every button is 44 px — 519 px; measured, a few pixels to spare). Before, the inspector's button
     was cut off first, then "3" (Surface Duo). The switch of the arrangements stands next to it (CanvasBy.svelte). What gives way, in turn: the word "columns" (≈55
     px), then "auto 1 2 3" go to "⋯", then the three buttons of the arrangements become one (CanvasBy.svelte) — so a laptop of 1440 px with the tree and the
     inspector (the bar has 696 px) keeps the columns in the bar. The widths the content of the bar needs, on the app's font (Inter), the widest of the four
     languages (Ukrainian): everything 684.5 px with a mouse, 761.5 under a finger; without the word 627.5 and 704.75; the fallback font of the scenarios needs less
     (663.75, 682.75). Measured by giving the bar a width (the narrowest where nothing is cut and the bar does not scroll). */
  .work-top { container: worktop / inline-size; }
  .cols-more { display: none; }
  @container worktop (max-width: 699.98px) { .cols-label { display: none; } }
  @container worktop (max-width: 639.98px) { .cols-seg { display: none; } .cols-more { display: inline-flex; } }
  @media (pointer: coarse) {
    @container worktop (max-width: 767.98px) { .cols-label { display: none; } }
    @container worktop (max-width: 715.98px) { .cols-seg { display: none; } .cols-more { display: inline-flex; } }
  }
  /* a workspace bot: one line under its workspace that leads to the section of bots */
  .bot-line { display: flex; align-items: center; justify-content: flex-start; gap: 6px; width: calc(100% - 12px); height: auto; min-height: 30px; margin-left: 12px; padding: 4px 8px 4px 10px; border: 1px solid transparent; border-radius: var(--r-2); background: transparent; color: var(--fg-2); font-size: 12.5px; text-align: left; white-space: normal; --ring: var(--bg-1); }
  .bot-line:hover { background: var(--bg-3); border-color: transparent; --ring: var(--bg-3); }
  /* a stopped workspace's switch "wake on a message" and its wake, under its row, as a bot's line stands */
  .ws-wake { margin: 2px 0 4px 12px; padding: 2px 8px 2px 10px; }
  /* (a name of two words stood in two lines beside a state cut to "quiet · …": one line, and the longer of the two gives way) */
  .bot-line .bn { flex: 0 1 auto; min-width: 0; color: var(--fg-1); font-weight: 600; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .bot-line .bs { flex: 1 1 auto; min-width: 0; color: var(--fg-3); overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .bot-line .bs.warn { color: var(--warn-text); }
  .bot-line > :global(svg) { flex: none; color: var(--fg-3); }
  .bot-line .call-mk { flex: none; display: inline-flex; align-items: center; gap: 3px; color: var(--accent); font-size: 12px; font-weight: 600; }
  .bot-line .vh { position: absolute; width: 1px; height: 1px; overflow: hidden; clip-path: inset(50%); white-space: nowrap; }
  /* the conversation reports to a notification channel: in words where there is room, as a dot on "⋯" where there is none */
  .thread-menu { position: relative; }
  @media (pointer: coarse) { .thread-menu::before { content: ''; position: absolute; inset: -6px 0; } }   /* (32 px high in a compact header: `::after` is the dot of the channel, below) */
  .thread-menu.ntf-on::after { content: ""; position: absolute; top: 3px; right: 5px; width: 7px; height: 7px; border-radius: 50%; background: var(--accent); }
  /* the chat of a step of a workflow: the way back to the step — in words where the header has them, the mark alone in the one row of a narrow column */
  .thread .t-head .thread-flow { position: relative; } .thread-flow .tf-w { display: none; }
  @container thread (min-width: 681px) { .thread-flow .tf-w { display: inline; } }
  @media (pointer: coarse) { .thread .t-head .thread-flow { height: 32px; min-height: 32px !important; } .thread-flow::after { content: ''; position: absolute; inset: -6px 0; } }
  @media (max-width: 599px), (pointer: coarse) and (max-height: 500px) and (max-width: 1099px) {
    .work-top { gap: 4px; }
    .work-top > .seg { min-width: 0; }
    .load-warning { flex-wrap: wrap; gap: 8px; }
    .retry, .open-workspaces { min-height: 44px; }
    .thread .t-head { gap: 8px; margin-bottom: 6px; }
    .thread .t-head > .av, .thread .t-head .meta, .thread-detail, .thread-action { display: none; }
    .t-mid { height: auto; }
    .thread-heading { flex: 1; display: flex; align-items: center; gap: 8px; }
    .thread .t-head h2 { flex: 1; min-width: 0; font-size: 15px; }
    .thread-summary { flex: 0 1 auto; width: auto; min-width: 0; max-width: 45%; }
    .thread .t-head .thread-menu { flex-shrink: 0; width: 44px; height: 32px; min-height: 32px !important; }
  }
  /* Narrow conversation column (≤ 680px: half of the desktop, an unfolded Fold, a laptop with the inspector) — the same compact header as on
     the phone: the title + "workspace · status" + "⋯" in one row; the model/mode chips and buttons live in the composer and the menu */
  @container thread (max-width: 680px) {
    .thread .t-head { gap: 8px; margin-bottom: 6px; }
    .thread .t-head > .av, .thread .t-head .meta, .thread-detail, .thread-action { display: none; }
    .t-mid { height: auto; }
    .thread-heading { flex: 1; display: flex; align-items: center; gap: 8px; }
    .thread .t-head h2 { flex: 1; min-width: 0; font-size: 15px; }
    .thread-summary { flex: 0 1 auto; width: auto; min-width: 0; max-width: 45%; }
    .thread .t-head .thread-menu { flex-shrink: 0; width: 44px; height: 32px; min-height: 32px !important; }
  }
  /* A low screen under a finger whose conversation is wider than that column (an unfolded Fold lying, 841×600 — the conversation is 761
     px wide, viewport.svelte.ts `lowScreen`) — the same one row: the full header stood in two rows of 44-px buttons there, 96 px of the
     600. To 1099 px of width, as the rule of a screen lower than 500 px above; with a mouse a low window keeps its header (its buttons
     are low and fit one row). `:where` keeps the rules as weak as those of the two blocks above: the margin under the header of a
     conversation laid out in width (app.css, `data-side-lower`) wins over them here too. */
  @media (pointer: coarse) and (max-width: 1099px) {
    :global(:where(html[data-short])) .thread .t-head { gap: 8px; margin-bottom: 6px; }
    :global(:where(html[data-short])) .t-mid { height: auto; }
    :global(:where(html[data-short])) .thread .t-head > .av, :global(:where(html[data-short])) .thread .t-head .meta, :global(:where(html[data-short])) .thread-detail, :global(:where(html[data-short])) .thread-action { display: none; }
    :global(:where(html[data-short])) .thread-heading { flex: 1; display: flex; align-items: center; gap: 8px; }
    :global(:where(html[data-short])) .thread .t-head h2 { flex: 1; min-width: 0; font-size: 15px; }
    :global(:where(html[data-short])) .thread-summary { flex: 0 1 auto; width: auto; min-width: 0; max-width: 45%; }
    :global(:where(html[data-short])) .thread .t-head .thread-menu { flex-shrink: 0; width: 44px; height: 32px; min-height: 32px !important; }
  }
  @media (max-width: 599px) {
    .work-content { padding: 4px 6px 6px; }
    .thread .t-head { gap: 6px; margin-bottom: 2px; }
  }
  @media (max-width: 380px) { .work-top > .to-canvas { display: none; } }
</style>
