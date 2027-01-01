<script module lang="ts">
  /** Each bot's common chat as the page last made sure of it (POST …/chat): when; what the bot's record said of its chat
   *  then (`asked`); which chat the service answered (null — not yet, or refused); and the number of the latest reading of
   *  the bots' records begun by the answer (`data.botsAsked`) — what a later reading says of the chat is news */
  const ensured = new Map<string, { at: number; asked: string | null; sid: string | null; read: number }>();
</script>

<script lang="ts">
  // The section of bots: the place of the former "Agents". Three places: "Bots" — the bots grouped by workspace, the chosen one's common chat or worker in the
  // centre; "Jobs" and "Roles" — the routines, runs, templates and skills of Routines.svelte. On a phone the list is one screen and the conversation the next. The
  // bot's views — its work, memory and settings — stand in one row under its head after the conversation's own tabs; a pinned one stands as a panel beside the
  // conversation while the width allows it (botViews.ts), any other opens in the main area over the conversation (a phone's too: no sheet any more). Under the
  // chosen bot stand its conversations: the common chat and the ones the owner opened next to it, each with its state in one word and the workers it started under
  // it; "+ chat" opens another, and a conversation is closed from its line or from the menu of its head. An open conversation is the same view as the common chat;
  // the right panel shows what the bot reads in the one that is open. Under a conversation stand its open tasks (in the code items), each with its state in one word
  // and the workers linked to it under it; the workers no open task names stay under the conversation that started them. A press on a task opens its conversation
  // and its card on the panel "Work". A conversation a wait will wake says when — "waiting ↻ until 15:40" —, one whose budget holds the bot's events "waits for
  // you"; "waits for an event" of a task and "waiting ↻" of a conversation are one colour, not the one of what waits for the owner. A worker's engine — its icon,
  // its name on a hover — and the limit it hit ("limit", what comes of it on a hover: moving to a free account of the pool, or until when) stand in its line. A
  // worker in a copy of its own has the mark of a copy (its branch on a hover and for a screen reader), and one with a plan says how far along it is, "3/5"; where
  // the chosen bot's workers stand is read for them as they change. The rooms of the bots — a chat of the owner and two to six bots of a workspace — stand first in
  // their workspace, and one of them is open in the place of a bot (`ui.roomSel`); "＋" asks what to make, a bot or a room. The room itself and the form of a new one
  // are a chunk of their own (roomsLite.ts `loadRooms`). A bot's chat in a room is no row under the bot; what the bot has started there — tasks, workers — stands
  // under "From rooms". All of it only with a service that names `bot_rooms`.
  import { copyAt } from '../botCopies';
  import { workersSig } from '../botProgress';
  import { roleLabel } from '../bots';
  import { summaryOf, jobsCount, soonWords } from '../botJobsLite';
  import { workerDoes } from '../workersView';
  import { untrack, tick, type Component, type Snippet } from 'svelte';
  import { loadFlowPage } from '../flowsLite';
  import { loadRooms, roomApi, roomOfChat, type RoomsPart } from '../roomsLite';
  import { rooms } from '../rooms.svelte';
  import { roomGone } from '../roomPlace';
  import RoomRowLine from '../RoomRowLine.svelte';
  import Unseen from '../Unseen.svelte';
  import { chatKey, marks, roomKey, Unread } from '../readMarks.svelte';
  import { ui, data, msg, actions, activity, ago, when, whenWords, botStateText, cutOff, engineIcon, engineTitle, type BotsTab, type BotStatus, type BotConv, type BotMain } from '../state.svelte';
  import { workerOf, limitOf, limitsNext, poolOf, factsOn } from '../botWorkers';
  import { agents, type Bot, type SessionInfo } from '../api';
  import { threadsOf, threadTitle, threadState, openIds, roomChats, liveIds } from '../botThreads';
  import { calls } from '../botCalls.svelte';
  import { firstWords, firstTone } from '../botRequests';
  import { statusKey, type Item } from '../botItems';
  import { threadWord } from '../botWaits';
  import { menu, type MenuItem } from '../menu.svelte';
  import { toast } from '../toast.svelte';
  import { t } from '../i18n';
  import Icon from '../Icon.svelte';
  import BotAvatar from '../BotAvatar.svelte';
  import { talk } from '../talk.svelte';
  import BotSide from '../BotSide.svelte';
  import BotForm, { forgetBotDraft, botDraftDirty, pruneBotDrafts, newBotForm, NEW_BOT } from '../BotForm.svelte';
  import BotTemplates from '../BotTemplates.svelte';
  import { placeFirst } from '../botFirst';
  import SessionPane from '../SessionPane.svelte';
  import ViewTabs from '../ViewTabs.svelte';
  import WsFiles from '../WsFiles.svelte';
  import { BotRead } from '../botRead.svelte';
  import { dockedFor, paneRoom, paneWidth, panesMay, isPane, PANE, PANE_MIN, PANE_STEP, NO_PANES, noPanesNow, VIEW_ICON, type BotView, type BotPane, type ViewTab } from '../botViews';
  import { fold } from '../fold.svelte';
  import WakeSwitch from '../WakeSwitch.svelte';
  import { countsOf, countsWords, queuedOf, wakeWords } from '../botInbox';
  import { accountNextOf, accountNextWords, spendOf, exhausted } from '../botLimits';
  import { offHold, offHoldWords, dayWord, limitUntil } from '../botPause';
  import Routines from './Routines.svelte';
  import { viewport } from '../viewport.svelte';

  const tab = $derived(ui.botsTab);
  // ---- the workflows: a tab of a service that names `flows`; their page is a chunk of its own, asked once the tab is opened
  const flowsOn = $derived(data.knows('flows') === true);
  let FlowPage = $state.raw<Component<{ head: Snippet }> | null>(null); let flowErr = $state('');
  // (the browser's words name a file of ours: they go to the console, the owner is told that the service was not reached)
  async function openFlows() { flowErr = ''; try { FlowPage = await loadFlowPage(); } catch (e) { console.warn('workflows: the part did not load —', e); flowErr = t('api.offline'); } }
  $effect(() => { const on = tab === 'flows', there = !!FlowPage; if (on && !there) untrack(() => void openFlows()); });
  // (the service was put back to one from before them while the tab was open; not known yet is not "no")
  $effect(() => { const no = data.knows('flows') === false, on = tab === 'flows'; if (no && on) untrack(() => { ui.flowWant = null; setTab('bots'); }); });
  /** the steps that wait for the owner or fell: the number on the tab, as "Inbox" have it */
  const flowsWait = $derived(flowsOn ? data.flowsOpen.length : 0);
  const TABS = $derived<[BotsTab, string][]>([['bots', t('bots.tab.bots')], ['tasks', t('bots.tab.tasks')], ['roles', t('bots.tab.roles')], ...(flowsOn ? [['flows', t('bots.tab.flows')] as [BotsTab, string]] : [])]);
  function setTab(k: BotsTab) { ui.botsTab = k; ui.popen = false; }
  /** The words of the switch stand whole, all four and the number beside the last one, whatever the language and the font: where they do not — a folded phone, the list of a laptop —
   *  they and their gaps are smaller (asked of the page, as the words of a phone's bar are: App.svelte `barLines`) */
  function wholeWords(seg: HTMLElement) {
    const cut = (b: HTMLElement) => { const g = document.createRange(), s = getComputedStyle(b); g.selectNodeContents(b); return g.getBoundingClientRect().width > b.clientWidth - parseFloat(s.paddingLeft) - parseFloat(s.paddingRight) + .5; };
    const look = () => { if (!seg.clientWidth) return; seg.classList.remove('tight'); if (seg.scrollWidth > seg.clientWidth || [...seg.querySelectorAll('button')].some(cut)) seg.classList.add('tight'); };
    const ro = new ResizeObserver(look), mo = new MutationObserver(look); ro.observe(seg); mo.observe(seg, { childList: true, characterData: true, subtree: true }); void document.fonts?.ready.then(look); look();
    return { destroy() { ro.disconnect(); mo.disconnect(); } };
  }
  /** the line of a bot says how many jobs it has and how soon the next runs (`jobs` of its record) — with a service that names them */
  const jobsOn = $derived(data.knows('bot_jobs') === true);
  let filter = $state<'all' | 'new' | 'waiting' | 'working'>('all');
  // ---- the rooms: their list is read while this one is on the screen
  const roomsOn = $derived(data.knows('bot_rooms') === true);
  $effect(() => { const on = roomsOn && tab === 'bots'; if (on) { untrack(() => rooms.show(true)); return () => rooms.show(false); } });
  /** A room, or the form of a new one, has the place of the chosen bot: asked before anything else where "no bot" means something */
  const roomOn = $derived(tab === 'bots' && ui.roomOn);
  /** How many workers stand under a conversation before "N more"; whose are all shown — by the conversation's session
   *  id, `orphans` for the workers no living conversation started */
  const WORKERS_SHOWN = 5;
  let allWorkers = $state<Record<string, boolean>>({});

  // ---- the list: bots grouped by workspace, each with its live state
  const statuses = $derived(new Map<string, BotStatus>(data.bots.map(b => [b.id, data.botStatus(b)])));
  // the records of every bot of the list's host's inbox — "queued N · not delivered M" of each, of its conversations — read once, then at their
  // signals (only with a service that has the inbox); they count as shown while this list is (state.svelte.ts `showBotInbox`)
  $effect(() => { const on = data.hasInbox(); const list = data.bots; const shownTab = tab === 'bots'; if (on && shownTab) return untrack(() => data.showBotInbox(list.map(b => b.id))); });
  /** "queued N · not delivered M" of a conversation of a bot, by its records — the words, and the two numbers its line shows (the title of
   *  the line stays whole); null — nothing */
  const convInbox = (b: Bot, chat: string | null): { words: string; queued: number; failed: number } | null => {
    const l = chat && data.hasInbox() ? data.botInbox[b.id] : null; if (!l) return null;
    const c = countsOf(l.entries.filter(e => e.chat === chat)); const words = countsWords(c);
    return words ? { words, queued: queuedOf(c), failed: c.failed } : null;
  };
  /** the bot's new sign-in a conversation takes later (`account_next` of its record) — in its line a key, the words in its title and for a
   *  screen reader; '' — none */
  const convNext = (s: SessionInfo | null): string => { const n = accountNextOf(s); void data.accounts; return n ? accountNextWords(n) : ''; };
  const st = (b: Bot): BotStatus => statuses.get(b.id) ?? data.botStatus(b);
  /** … and as his portrait shows it: while he speaks in a conversation by voice it moves as it does while he answers. */
  const face = (b: Bot, kind: BotStatus['kind']): BotStatus['kind'] => (kind !== 'waiting' && kind !== 'stopped' && talk.speaks(b.workspace, [b.chat_session, ...(b.threads ?? []).map((x) => x.session)]) ? 'working' : kind);
  /** "waiting for you N": the bots who wait, and the rooms that stand — a room in which a bot waits is counted by
  that bot */
  const waitingAll = $derived(data.bots.filter(b => st(b).waiting > 0).length + (roomsOn ? data.roomsOpen.length : 0));
  // "new" — the bots a chat of whose has something the owner has not seen, and such rooms
  const unread = new Unread();
  $effect(() => { if (filter === 'new') unread.hold([...data.bots.filter(b => marks.ofBot(b) > 0).map(b => b.id), ...marks.bots]); else unread.drop(); });
  const shown = $derived(data.bots.filter(b => filter === 'all' || (filter === 'new' ? unread.has(b.id) : filter === 'waiting' ? st(b).waiting > 0 : st(b).working > 0)));
  const shownRooms = $derived((roomsOn ? rooms.list ?? [] : []).filter(r => filter === 'all' || (filter === 'new' ? unread.has(roomKey(r.id)) : r.state === filter)));
  /** "Mark as read" or "Mark as unread", from a line of the list: of a bot — all its chats, or its main one put aside */
  const menuMarks = (el: HTMLElement, items: MenuItem[]) => { if (items.length) menu.show(el, items); };
  function botMarks(b: Bot): MenuItem[] {
    const own = [...liveIds(b)].map(id => chatKey(b.workspace, id)).filter(k => marks.n(k) > 0); if (own.length > 1) return [{ icon: 'checkc', label: t('rd.read'), on: () => marks.readAll(own) }];
    return own.length ? marks.menu(own[0]) : convMarks(b, b.chat_session);
  }
  /** (a chat of a workspace that does not run has no record here, and may have a number) */
  const convMarks = (b: Bot, id: string | null | undefined): MenuItem[] => { const s = id ? (data.infoOf({ project: b.workspace, kind: 'session', id }) as SessionInfo | null) : null; return s ? marks.menuOf(b.workspace, s) : id ? marks.menu(chatKey(b.workspace, id), false) : []; };
  const groups = $derived.by(() => {
    const order = data.projects.map(p => p.name); const rs = shownRooms;
    const names = [...new Set([...shown, ...rs].map(b => b.workspace))].sort((a, b) => (order.indexOf(a) + 1 || 1e6) - (order.indexOf(b) + 1 || 1e6) || a.localeCompare(b));
    return names.map(ws => { const p = data.project(ws); return { ws, running: p?.status === 'running', rooms: rs.filter(r => r.workspace === ws), bots: shown.filter(b => b.workspace === ws).sort((x, y) => x.created_at - y.created_at || x.name.localeCompare(y.name)) }; });
  });

  // ---- the chosen bot and what of it is open: its common chat, a conversation open next to it, or a worker
  // (while a room has its place there is no such bot: his panels, his tasks and his common chat are not asked for)
  const cur = $derived.by(() => { const b = data.bot(ui.botSel); return roomOn ? null : b; });
  /** the workspace of what is open — the bot's, the room's */
  const curWs = $derived((roomOn ? rooms.one(ui.roomSel)?.workspace : cur?.workspace) ?? null);
  const curId = $derived(cur?.id ?? null);
  const curSt = $derived(cur ? st(cur) : null);
  const wsUp = $derived(!!cur && data.project(cur.workspace)?.status === 'running' && data.project(cur.workspace)?.reachable !== false);
  const workers = $derived(cur ? data.botWorkers(cur) : []);
  const tree = $derived(cur ? data.botTree(cur) : null);
  // ---- the chosen bot's tasks (the service's copy, read for the bot that is shown and again at its hub's signal)
  $effect(() => { const id = curId; const shownTab = tab === 'bots'; if (id && shownTab) untrack(() => data.wantBotItems(id)); });
  const copy = $derived(curId ? data.botItems[curId] ?? null : null);
  /** The chosen bot's places in the rooms, by its record and by the marks of the tree */
  const places = $derived.by(() => { const b = cur; const list = b ? data.project(b.workspace)?.sessions ?? [] : []; return new Set([...roomChats(b).keys(), ...list.filter(s => roomOfChat(s) !== null).map(s => s.id)]); });
  /** …and the workers they started that stand under no task: with the tasks of `placed`, the group "From
  rooms" */
  const roomWorkers = $derived.by(() => { const list = tree?.orphans ?? []; const inRooms = places; const { taken } = placed; return list.filter(w => !!w.bot?.by && inRooms.has(w.bot.by) && !taken.has(w.id)); });
  /** What stands under each conversation (its key: `chat` or the session): its open tasks, by number, each with the workers linked to it — a worker under the first
   *  open task that names it, wherever the worker was started —; and the workers no open task names (`taken` are the others). A task whose conversation is not one
   *  of the bot's living ones any more stands under the common chat: the platform moves it there at its next look. One of a room — under "From rooms", key `rooms`.
   *  (Everything is read before the conditions: Svelte 5.57 keeps what a derived value's last run read.) */
  const placed = $derived.by(() => {
    const b = cur; const tr = tree; const c = copy; const inRooms = places;
    const under = new Map<string, { item: Item; workers: SessionInfo[] }[]>(); const taken = new Set<string>();
    if (!b || !tr || !c?.supported) return { under, taken };
    const live = openIds(b);
    const byId = new Map([...tr.convs.flatMap(x => x.workers), ...tr.orphans].map(w => [w.id, w]));
    for (const it of c.items) {
      const home = inRooms.has(it.chat) ? 'rooms' : it.chat !== b.chat_session && live.has(it.chat) ? it.chat : 'chat';
      const ws = it.links.filter(l => l.kind === 'worker').map(l => byId.get(l.ref)).filter((w): w is SessionInfo => !!w && !taken.has(w.id));
      for (const w of ws) taken.add(w.id);
      const list = under.get(home) ?? []; list.push({ item: it, workers: ws }); under.set(home, list);
    }
    return { under, taken };
  });
  /** the number of the task whose card is open, when it is this bot's */
  const cardN = $derived.by(() => { const o = ui.botItem; const id = curId; return o && o.bot === id ? o.n : null; });
  function openItem(b: Bot, it: Item) { ui.openItem(b, it, copy?.epoch ?? null); }
  // What is open — `thread`, `isWorker`, `open` below — reaches the conversation's own view as its props, and that view reads
  // them once more while it is taken down, with the values from before the change. Svelte (5.57) runs a derived again for
  // that and keeps the dependencies of that run: a derived whose condition then stops short of a signal it read last time
  // is left with its new value and without that signal — it never follows it again (a conversation opened from the common
  // chat stayed as it was when opened: a rename, the end of its turn, its closing elsewhere did not reach the head). So
  // each of the three reads all it may need first, whatever the values: its dependencies are the same in every run.
  /** the conversation open next to the common chat, when that is what is open */
  const thread = $derived.by((): BotConv | null => { const sub = ui.botSub; const convs = tree?.convs ?? []; return sub === 'chat' ? null : convs.find(c => !c.common && c.id === sub) ?? null; });
  /** the conversation the right panel is about: the open one, or the one that started the open worker; null — the common chat */
  const panelThread = $derived(cur ? data.botPanelThread(cur, ui.botSub) : null);
  /** A conversation's title: the common chat's own words; the session's name; for one the tree does not have — when it
   *  was opened */
  /** "Opened by the bot from 'Main chat'" — the conversation it was opened from by the app's name of it; one the app does not have — "Opened by
  the bot" */
  const openedByWords = (b: Bot, from: string | undefined): string => { const s = from ? data.project(b.workspace)?.sessions.find(x => x.id === from) : null; const n = from && from === b.chat_session ? t('bots.chat') : s ? threadTitle(s) : ''; return n ? t('rq.ob.markFrom', { from: n }) : t('rq.ob.mark'); };
  const convTitle = (c: BotConv) => (c.common ? t('bots.chat') : threadTitle(c.session) || t('bots.th.untitled', { when: when(c.created_at) }));
  /** What the page was answered about a bot's common chat, and the number of the latest reading of the bots' records
   *  begun by then. It is a bridge to the next reading of the record, not the truth: the record is. The answer stands in
   *  for the record only while the records the page holds come from a reading begun no later than the answer; once a
   *  later one has come, the chat is the one the record names — another chat when it was started anew on another
   *  device, none when the engine was changed (the service clears the chat and the conversations next to it). */
  let chatIds = $state<Record<string, { sid: string; read: number }>>({});
  let chatErr = $state<Record<string, string>>({});
  let opening = $state('');
  const chat = $derived.by((): SessionInfo | null => {
    if (!cur) return null;
    // (all it may need is read first, whatever the values — see above)
    void data.ws; const read = data.botsRead; const mine = chatIds[cur.id]; const recorded = data.botChatOf(cur);
    const own = mine ? (data.infoOf({ project: cur.workspace, kind: 'session', id: mine.sid }) as SessionInfo | null) : null;
    return mine && read <= mine.read && own ? own : recorded;
  });
  /** the common chat the chosen bot's record names */
  const curChat = $derived(cur?.chat_session ?? null);
  const isWorker = $derived.by(() => { const sub = ui.botSub; const th = thread; const ws = workers; return !!cur && sub !== 'chat' && !th && ws.some(w => w.id === sub); });
  const open = $derived.by((): SessionInfo | null => { const sub = ui.botSub; const worker = isWorker; const th = thread; const common = chat; const ws = workers; return worker ? ws.find(w => w.id === sub) ?? null : th ? th.session : common; });
  /** A conversation of the bot by its record while its workspace takes no message — stopped, starting, its agent silent — with a
   *  service that has the host's inbox: its common chat or the one open next to it is shown all the same, the feed the device keeps,
   *  and what the owner writes waits in the inbox (the tree has no session of a stopped workspace). A worker — no */
  const downConv = $derived.by((): string | null => { const b = cur; const sub = ui.botSub; const up = wsUp; const on = data.hasInbox(); if (!b || up || !on) return null; return sub === 'chat' ? b.chat_session : threadsOf(b).some(x => x.session === sub) ? sub : null; });
  /** what the head over such a conversation says: stopped, starting, its agent silent */
  const downTitle = $derived.by(() => { const b = cur; const p = b ? data.project(b.workspace) : undefined; if (!b) return ''; return t(p?.status === 'running' ? 'ib.down.unreachable' : data.startingOf(b.workspace) ? 'ib.down.starting' : 'ib.down.stopped', { ws: b.workspace }); });
  /** …and whether it invites the owner to write: not while no new message is recorded — the core's spending limit is used up by the
   *  service's verdict (said of this workspace: `data.spendSaid`) or holds the wake (`held: "budget"`): the inbox answers 402 then,
   *  and the composer says so (Chat.svelte `downSpent`) — "the message is recorded on the host" would not be true */
  const downShut = $derived.by(() => {
    const b = cur; const p = b ? data.project(b.workspace) : undefined; const w = b ? data.wakeOf(b.workspace) : null; const on = data.wakes(); const starting = b ? data.startingOf(b.workspace) : false;
    const out = !!b && data.spendSaid(p?.status === 'running') && exhausted(spendOf(b));
    return out || (on && p?.status !== 'running' && !starting && w?.state === 'held' && w.held === 'budget');
  });
  const chatPresent = $derived(!!chat);
  /** the page "New bot" is open: it takes the main area — a phone's screen —, the list stays, no bot is chosen in it */
  const newOpen = $derived(!!ui.botNew && tab === 'bots');
  /** a new bot's draft is there: the mark at "＋" */
  const newDirty = $derived(botDraftDirty(NEW_BOT));
  /** the form of a new room is open, and so is it with the page "New bot": a phone's screen is it, whichever was seen before */
  const newRoomOpen = $derived(roomOn && !!ui.roomNew);
  const phoneList = $derived(ui.isPhone && !newOpen && !newRoomOpen && (ui.botView === 'list' || (!cur && !roomOn)));
  // ---- the room on the stage: its part of the app is asked for once the room is on the screen
  const roomShown = $derived(roomOn && !phoneList);
  let roomsPart = $state.raw<RoomsPart | null>(null); let roomErr = $state('');
  async function openRoomsPart() { roomErr = ''; try { roomsPart = await loadRooms(); } catch (e) { console.warn('rooms: the part did not load —', e); roomErr = t('api.offline'); } }
  $effect(() => { const on = roomShown, there = !!roomsPart; if (on && !there) untrack(() => void openRoomsPart()); });
  function pickRoom(id: string) { ui.openRoom(id); allWorkers = {}; }
  // A room that is gone — deleted on another device, or an old notification led to it: the list of bots again, with a word about it. What the list lacks is asked for by its address before that is
  // said: a room made this moment is not in a list read before it. (On a phone's list there is nothing to take away and nothing to say)
  $effect(() => {
    const id = ui.roomSel; const known = !!rooms.one(id); const read = roomsOn && rooms.list !== null;
    if (!id || known || !read) return;
    untrack(() => void roomApi.open(id, { limit: 1 }).catch((e) => { if ((e as { why?: string }).why !== 'gone' || ui.roomSel !== id) return; if (roomShown) roomGone(id); else ui.roomSel = null; }));
  });

  // ---- the bot's views (botViews.ts). One row under the bot's head names them: the conversation's own tabs, then "Work N · Memory ·
  // Settings". A pinned view stands as a panel beside the conversation while the width allows it, and then has no tab; a view that is
  // a tab opens in the main area, over the conversation.
  const uid = $props.id();
  /** what the views of the chosen bot read and keep, one for all of them (botRead.svelte.ts): another bot starts empty */
  const rd = $derived(curId ? untrack(() => new BotRead(curId, ui.isPhone)) : null);
  let stageEl = $state<HTMLElement | null>(null);
  let listEl = $state<HTMLElement | null>(null);
  /** the width of the main area without the list (the rule's `avail`), and of the section with its list (`stage`, for the 60 % of a
   *  panel's room) — measured at the place no panel changes, or the layout would flicker at a threshold */
  let avail = $state(0);
  let stage = $state(0);
  $effect(() => {
    const el = stageEl; if (!el || typeof ResizeObserver !== 'function') return;
    const measure = () => { const w = el.getBoundingClientRect().width; const l = listEl; avail = w; stage = w + (l && getComputedStyle(l).position !== 'absolute' ? l.getBoundingClientRect().width : 0); };
    measure(); const ro = new ResizeObserver(measure); ro.observe(el);
    return () => ro.disconnect();
  });
  /** no panel at all: a window narrower than 900 px (the phone's layout among them), a window a fold divides — not a low window: a
   *  tablet's keyboard makes it low, and the panel typed in stays (botViews.ts) */
  let narrowPanes = $state(typeof matchMedia === 'function' && matchMedia(NO_PANES).matches);
  $effect(() => { if (typeof matchMedia !== 'function') return; const m = matchMedia(NO_PANES); const f = () => { narrowPanes = m.matches; }; f(); m.addEventListener('change', f); return () => m.removeEventListener('change', f); });
  // …and a fold, as the one source says it (fold.svelte.ts)
  const noPanes = $derived(narrowPanes || noPanesNow(fold.span));
  /** the bot's views now, in the row's order: its files while a conversation is shown with them */
  const viewList = $derived<BotView[]>(['chat', ...(open ? ['files' as const] : []), 'work', 'memory', 'settings']);
  /** the panels that stand (everything is read before the conditions: Svelte 5.57 keeps what a derived value's last run read) */
  // (a low screen: a panel leaves the conversation its basis there, so that it is laid out in width — botViews.ts `LOW_CONV`)
  const docked = $derived.by((): BotPane[] => { const c = cur; const no = noPanes; const a = avail; const v = viewList; const p = ui.botPinned; const low = viewport.side; return c && !no && a > 0 ? dockedFor(v, p, a, low) : []; });
  const FOCUSABLE = 'a[href], button:not([disabled]), input:not([disabled]), select:not([disabled]), textarea:not([disabled]), [tabindex]:not([tabindex="-1"])';
  const focusables = (el: Element) => [...el.querySelectorAll<HTMLElement>(FOCUSABLE)].filter(x => x.getClientRects().length > 0);
  /** A view open in the main area came to stand as a panel: the main area goes back to the conversation at once, and the keyboard's
   *  focus that was in the view goes to the same place in the panel — the view is drawn anew there, from the same reader */
  function moveToPanel(v: BotPane) {
    const a = document.activeElement as HTMLElement | null;
    const from = a?.closest<HTMLElement>(`[data-bot-pane="${v}"]:not([data-docked])`) ?? null;
    const at = from && a ? focusables(from).indexOf(a) : -1;
    ui.botMain = 'chat';
    if (!from) return;
    void tick().then(() => {
      const pane = stageEl?.querySelector<HTMLElement>(`[data-bot-pane="${v}"][data-docked]`); if (!pane) return;
      const body = pane.querySelector<HTMLElement>('[data-pane-body]');
      ((at >= 0 && body ? focusables(body)[at] : null) ?? pane.querySelector<HTMLElement>('[data-pane-title]'))?.focus();
    });
  }
  // what stands is the app's to know (ui.showBotView); when the window changes: a view of the main area that came to stand goes there,
  // and a panel that no longer fits goes back to the tabs — the main area stays as it is, the focus that was in the panel goes to its tab
  $effect.pre(() => {
    const d = docked;
    untrack(() => {
      const was = ui.botDocked;
      if (d.length === was.length && d.every((v, i) => v === was[i])) return;
      const a = document.activeElement as HTMLElement | null;
      const left = a?.closest<HTMLElement>('[data-bot-pane][data-docked]')?.dataset.botPane;
      ui.botDocked = d;
      if (left && !(d as string[]).includes(left)) void tick().then(() => document.querySelector<HTMLElement>(`[data-bot-views] [data-bot-view="${left}"]`)?.focus());
      const m = ui.botMain; if (m !== 'chat' && (d as string[]).includes(m)) moveToPanel(m);
    });
  });
  // the section left: nothing stands (a view asked for from elsewhere opens in the main area, and goes to its panel once it stands)
  $effect(() => () => { ui.botDocked = []; });
  // a view asked for that stands as a panel: the focus at its title, and the panel lit for a second — a frame of the accent, so that the
  // pick is seen by a mouse too (the focus at the title is drawn for the keyboard alone)
  let lit = $state<BotPane | null>(null);
  let litT: ReturnType<typeof setTimeout> | undefined;
  $effect(() => () => clearTimeout(litT));
  $effect(() => {
    const f = ui.botFocus; if (!f) return;
    untrack(() => void tick().then(() => {
      const pane = stageEl?.querySelector<HTMLElement>(`[data-bot-pane="${f.view}"][data-docked]`);
      pane?.querySelector<HTMLElement>('[data-pane-title]')?.focus();
      if (pane) { lit = f.view; clearTimeout(litT); litT = setTimeout(() => (lit = null), 1000); }
      if (ui.botFocus === f) ui.botFocus = null;
    }));
  });
  /** the views on the screen: the panels, and the one the main area shows (a phone's list shows none) */
  const onScreen = $derived.by((): BotView[] => { const d = docked; const m = ui.botMain; const seen = !ui.isPhone || ui.botView === 'chat'; return [...d, ...(m !== 'chat' && seen ? [m] : [])]; });
  const memoryShown = $derived(onScreen.includes('memory'));
  /** "Work" or "Memory" is on the screen (a value, not the list: the list is made anew at every reading of the bots) */
  const ctxShown = $derived(tab === 'bots' && (onScreen.includes('work') || memoryShown));
  // "bot context" is read while "Work" or "Memory" is on the screen: when one of them comes, for another conversation of the bot, and
  // every half a minute while nothing is being typed or answered — one read for both (botRead.svelte.ts); one of them coming while the
  // other is there reads nothing
  $effect(() => {
    const r = rd; const want = ctxShown; const th = panelThread;
    if (!r || !want) return;
    untrack(() => void r.load(th));
    const h = setInterval(() => r.tick(), 30000);
    return () => clearInterval(h);
  });
  /** the engine the chat it is read for is on, by the chat's own record: "Work" and "Memory" speak of that engine — its model, its window, the retelling
   *  it was given —, so a chat that has gone to another one is read at once, not at the next half a minute */
  const ctxEngine = $derived.by(() => { const at = panelThread ?? curChat; return at && cur ? data.project(cur.workspace)?.sessions.find(x => x.id === at)?.agent ?? null : null; });
  let ctxWas: { at: string; engine: string } | null = null;
  $effect(() => {
    const engine = ctxEngine; const at = panelThread ?? curChat; if (!engine || !at) return;
    untrack(() => { if (ctxWas?.at === at && ctxWas.engine !== engine && ctxShown) void rd?.load(rd.thread, true, true); ctxWas = { at, engine }; });
  });
  /** "Read again": what the bot reads, and on "Work" its tasks too — for every view of the bot */
  function reload(v: BotView) { void rd?.load(); if (v === 'work' && cur) void data.loadBotItems(cur.id); }
  const mainSel = $derived(ui.botMain === 'chat' ? null : ui.botMain);
  function pickMain(k: string | null) { ui.botMain = (k ?? 'chat') as BotMain; }
  /** the bot's views in the row: those that do not stand; in a worker's row after a line, named as the bot's; "Work" with the number of
   *  the bot's workers (the list's), none for none */
  const botTabs = $derived.by((): ViewTab[] => {
    const d = docked; const n = workers.length; const worker = isWorker; const unsaved = settingsDirty;
    return (['work', 'memory', 'settings'] as const).filter(v => !d.includes(v)).map((v, i) => ({
      key: v, icon: VIEW_ICON[v], label: t(`bots.v.${v}`), n: v === 'work' && n ? n : undefined, sep: worker && i === 0,
      name: v === 'work' && n ? t(worker ? 'bots.v.botWorkN' : 'bots.v.workN', { n }) : v === 'settings' && unsaved ? t('bf.unsavedTab', { view: worker ? t(`bots.v.bot.${v}`) : t(`bots.v.${v}`) }) : worker ? t(`bots.v.bot.${v}`) : undefined,
      unsaved: v === 'settings' && unsaved,
    }));
  });
  /** the form of the chosen bot has what is not saved (BotForm.svelte's state): a dot at "Settings" and at the panel's title */
  const settingsDirty = $derived(!!curId && botDraftDirty(curId));
  // the forms of bots removed on another device go with the list read whole (a failed read removes nothing)
  $effect(() => { const ok = data.botsLoaded && !data.botsError; const ids = data.bots.map(b => b.id); if (ok) untrack(() => pruneBotDrafts(new Set(ids))); });
  /** a panel's title: "Files", "Work", "The bot’s memory", "The bot’s settings" */
  const paneTitle = (v: BotPane) => (v === 'files' ? t('agents.tabFiles') : v === 'work' ? t('bots.v.work') : t(`bots.v.bot.${v}`));
  // ---- "wider" and "narrower" of a panel (the inspector's step, 180 px): a panel is as wide as the layout makes it until they are
  // pressed; the device keeps the width given, by view
  const widthOf = (v: BotPane) => paneWidth(v, docked, ui.botPaneW, avail, stage, viewport.side);
  const roomOf = (v: BotPane) => paneRoom(v, docked, ui.botPaneW, avail, stage, viewport.side);
  function paneStep(v: BotPane, dir: 1 | -1) {
    const w = { ...ui.botPaneW };
    // the first press writes every standing panel's width as it is now, measured: the conversation alone gives way to the one that grows
    const low = viewport.side;
    for (const k of docked) if (!paneWidth(k, docked, w, avail, stage, low)) { const el = stageEl?.querySelector<HTMLElement>(`[data-bot-pane="${k}"][data-docked]`); if (el) w[k] = Math.round(el.getBoundingClientRect().width); }
    const now = paneWidth(v, docked, w, avail, stage, low) || w[v] || PANE[v].basis;
    const room = Math.max(PANE_MIN, paneRoom(v, docked, w, avail, stage, low));
    w[v] = Math.max(PANE_MIN, Math.min(now + dir * PANE_STEP, room));
    ui.setBotPaneW(w);
  }
  /** "Panels next to the conversation": the views that may stand, ticked when pinned; the menu stays open for the
  next one */
  function panesMenu(el: HTMLElement) {
    const items = (): MenuItem[] => viewList.filter(isPane).map(v => ({ icon: VIEW_ICON[v], label: v === 'files' ? t('agents.tabFiles') : t(`bots.v.${v}`), checked: ui.botPinned.includes(v), keep: true, on: () => { ui.pinBotPane(v, !ui.botPinned.includes(v)); menu.items = items(); } }));
    menu.show(el, items());
  }

  async function ensureChat(b: Bot, fresh = false) {
    if (opening === b.id && !fresh) return;
    const at = Date.now(); const asked = data.bot(b.id)?.chat_session ?? null;
    opening = b.id; chatErr = { ...chatErr, [b.id]: '' }; ensured.set(b.id, { at, asked, sid: null, read: 0 });
    try {
      const r = await agents.botChat(b.id, fresh);
      const sid = typeof r?.session === 'string' ? r.session : r?.session?.id;
      if (sid) {
        placeFirst(b.id, b.workspace, sid);
        const read = data.botsAsked;
        chatIds = { ...chatIds, [b.id]: { sid, read } }; ensured.set(b.id, { at, asked, sid, read });
        if (!data.infoOf({ project: b.workspace, kind: 'session', id: sid })) await data.loadWs();
      }
      if (fresh) { ui.botSub = 'chat'; toast(t('bots.freshDone')); }
      void data.loadBots();
    } catch (e) { chatErr = { ...chatErr, [b.id]: msg(e) }; }
    finally { if (opening === b.id) opening = ''; }
  }
  // The chosen bot's common chat is made sure of when it is shown: the service keeps the stored one or starts a new one,
  // and puts the bot's files in place. Once per bot while the page lives; again only when the chat has gone from the tree
  // — not more often than every 15 s.
  $effect(() => {
    const id = curId; const up = wsUp; const present = chatPresent; const wanted = tab === 'bots' && !isWorker && !thread && !phoneList;
    if (!id || !up || !wanted) return;
    untrack(() => {
      const b = data.bot(id); if (!b) return;
      const e = ensured.get(id);
      if (!e || (!present && Date.now() - e.at > 15000)) void ensureChat(b);
    });
  });
  // …and at once when the bot's record, read after the service answered, names another chat than that answer, or none:
  // the engine was changed, the chat was started anew on another device. Once for each thing the record comes to say —
  // what it said when the chat was last asked for is no news —, so nothing here asks again and again whatever the service
  // answers, and the list's own readings (every 10 s) ask nothing by themselves. A request that was refused is not
  // repeated: the owner asks again.
  $effect(() => {
    const id = curId; const up = wsUp; const says = curChat; const read = data.botsRead; const wanted = tab === 'bots' && !isWorker && !thread && !phoneList;
    if (!id || !up || !wanted) return;
    untrack(() => {
      const b = data.bot(id); const e = ensured.get(id);
      if (b && e && e.sid !== null && read > e.read && says !== e.sid && says !== e.asked) void ensureChat(b);
    });
  });
  // a computer opens on a bot: the one waiting for the owner, else the first
  $effect(() => {
    if (roomOn || ui.isPhone || tab !== 'bots' || !data.botsLoaded || !data.bots.length || data.bot(ui.botSel)) return;
    untrack(() => { const first = data.bots.find(b => st(b).waiting > 0) ?? groups[0]?.bots[0] ?? data.bots[0]; ui.botSel = first.id; ui.botSub = 'chat'; });
  });
  // a worker that is gone, a conversation closed since (on another device too) gives way to the common chat; a phone left
  // on the conversation of a bot that is gone goes back (a worker just started may not be in the tree yet, a conversation
  // opened elsewhere not in the record: both are read once more before giving up on what was open)
  let subCheck = '';
  $effect(() => {
    if (!cur || ui.botSub === 'chat' || !data.botsLoaded || isWorker || thread || !data.ws) return;
    const sub = ui.botSub; if (subCheck === sub) return; subCheck = sub;
    untrack(() => { void Promise.all([data.loadWs(), data.loadBots()]).then(() => { const b = data.bot(ui.botSel); if (ui.botSub === sub && (!b || (!data.botWorkers(b).some(w => w.id === sub) && !threadsOf(b).some(x => x.session === sub)))) ui.botSub = 'chat'; subCheck = ''; }); });
  });
  $effect(() => { if (ui.isPhone && ui.botView === 'chat' && data.botsLoaded && !cur && !roomOn) untrack(() => (ui.botView = 'list')); });

  function pick(b: Bot) { ui.roomSel = null; ui.roomNew = null; ui.botSel = b.id; ui.botSub = 'chat'; ui.botMain = 'chat'; ui.botNew = null; ui.popen = false; if (ui.isPhone) ui.botView = 'chat'; allWorkers = {}; }
  function pickSub(b: Bot, sub: string) { ui.botSel = b.id; ui.botSub = sub; ui.botMain = 'chat'; ui.botNew = null; ui.popen = false; if (ui.isPhone) ui.botView = 'chat'; }
  // ---- a conversation next to the common chat is opened and closed. What the service refuses is shown in its own words
  // at what it is about and where the owner pressed: a refusal to open — under "+ chat" of the bot and over the
  // conversation that is open (the menu of its head opens one too); a refusal to close — at the conversation's line and
  // over the conversation itself. A phone shows one of the two at a time, and so does a window whose list is a drawer
  /** the bot a conversation is being opened for, or the conversation being closed */
  let threadBusy = $state('');
  let listErr = $state<Record<string, string>>({});
  let threadErr = $state<Record<string, string>>({});
  /** The bot's record as the service gave it back after an open or a close. The list is read anew besides: a reading
   *  begun before the change would otherwise bring the old record back for one round. Waited for only when the answer
   *  carried no record. */
  /** …and the owner is still with this bot: a room he has opened meanwhile is not taken from him by what comes back late */
  const still = (b: Bot) => ui.botSel === b.id && !ui.roomOn;
  const took = async (b: Bot, next: Bot | undefined) => { const fits = next?.id === b.id; if (fits) data.bots = data.bots.map(x => (x.id === b.id ? next : x)); const read = data.loadBots(); if (!fits) await read; };
  async function openThread(b: Bot) {
    if (threadBusy) return;
    threadBusy = b.id; listErr = { ...listErr, [b.id]: '' };
    const had = new Set(threadsOf(b).map(x => x.session));
    try {
      const r = await agents.botThreadOpen(b.id);
      await took(b, r?.bot);
      const sid = r?.thread?.session ?? r?.session?.id;
      // the tree may not have the new session yet: it is read once, so that the conversation opens on its feed
      if (sid && !data.infoOf({ project: b.workspace, kind: 'session', id: sid })) await data.loadWs();
      if (sid && still(b)) pickSub(b, sid);
    } catch (e) {
      // 502: the conversation is there and only the workspace's settings lag — the list is read again, the conversation
      // opens, and the service's words stand at it
      if ((e as { status?: number }).status === 502) {
        await data.loadBots();
        const fresh = threadsOf(data.bot(b.id)).find(x => !had.has(x.session));
        if (fresh) { threadErr = { ...threadErr, [fresh.session]: msg(e) }; await data.loadWs(); if (still(b)) pickSub(b, fresh.session); return; }
      }
      listErr = { ...listErr, [b.id]: msg(e) };
    } finally { threadBusy = ''; }
  }
  async function closeThread(b: Bot, c: BotConv) {
    const id = c.id; if (!id || c.common || threadBusy) return;
    // the question is asked always. A conversation whose session the workspace's list does not have is asked about in
    // its own words: the list may be cut, the session may be there — the owner agrees to what a close does then too
    // (the service asks the workspace about such a session itself: gone — closed; there and at rest — closed, and it
    // stays an ordinary conversation; there and busy, or not to be asked — refused, 409 or 502, like any other close)
    const gone = c.state === 'missing';
    if (!window.confirm(t(gone ? 'bots.th.closeConfirmGone' : 'bots.th.closeConfirm', { title: convTitle(c) }))) return;
    threadBusy = id; threadErr = { ...threadErr, [id]: '' };
    const left = () => { if (ui.botSel === b.id && ui.botSub === id) ui.botSub = 'chat'; };
    try {
      const r = await agents.botThreadClose(b.id, id);
      await took(b, r?.bot); left();
      toast(t(gone ? 'bots.th.closedGone' : 'bots.th.closed'), 'info');
    } catch (e) {
      const status = (e as { status?: number }).status;
      // 404: it was closed meanwhile, here or on another device; 502: it is closed and only the workspace's settings lag —
      // the list is read again, the conversation is gone from it, and the service's words stand under the bot's list
      if (status === 404 || status === 502) {
        await data.loadBots();
        if (!threadsOf(data.bot(b.id)).some(x => x.session === id)) { left(); if (status === 502) listErr = { ...listErr, [b.id]: msg(e) }; return; }
      }
      threadErr = { ...threadErr, [id]: msg(e) };
    } finally { threadBusy = ''; }
  }
  // ---- the page "New bot" (a dialog over the app before it, BotLayer.svelte): "＋" in the list's head and the button of an empty list open
  // it in the main area, the first field takes the focus; "Cancel" drops its draft at once and goes back to the bot that was open, the focus
  // at "＋"; a phone's "Back" goes to the list and keeps the draft; a bot made — its chat, "created"
  const firstField = () => document.querySelector<HTMLElement>('[data-bot-new] .bot-form :is(select, input, textarea, button):not(:disabled)');
  // a service that names `bot_templates` — "＋" opens "Bot templates" first; a form begun and left opens as it was
  let tplOpen = $state(false);
  let presses = 0;
  const newForm = (template?: string | null) => { ui.popen = false; tplOpen = false; ui.botNew = { workspace: ui.botNew?.workspace ?? curWs, ...(template === undefined ? {} : { template, press: ++presses + Date.now() }) }; ui.roomSel = null; ui.roomNew = null; void tick().then(() => firstField()?.focus()); };
  function create() { if (data.knows('bot_templates') === true && !newDirty && !newBotForm()?.busy) { ui.popen = false; tplOpen = true; } else newForm(); }
  // "＋" asks what to make, a bot or a room — with a service that has none it makes a bot, as it did. "Cancel" of the form of a room goes back to what was open, on a phone to the list
  function add(e: MouseEvent) {
    if (!roomsOn) { create(); return; }
    e.stopPropagation(); menu.show(e.currentTarget as HTMLElement, [{ header: true, label: t('rm.add') }, { icon: 'bot', label: t('rm.add.bot'), on: create }, { icon: 'room', label: t('rm.add.room'), on: () => { const workspace = curWs ?? data.bot(ui.botSel)?.workspace ?? null; ui.popen = false; tplOpen = false; ui.botNew = null; ui.roomNew = { workspace }; } }]);
  }
  function cancelRoom() { ui.roomNew = null; void tick().then(() => plus()?.focus()); }
  const addName = $derived(newDirty ? t('bf.newDraft') : roomsOn ? t('rm.add') : t('bots.new'));
  /** closed with nothing chosen: the focus to where it was — "＋" while the list is seen, else the button that opens the list; the form's own button */
  function tplShut() { tplOpen = false; void tick().then(() => requestAnimationFrame(() => { if (ui.section === 'routines' && !ui.botNew) plus()?.focus(); })); }
  // the first message of a bot just made goes to the field of its main chat whenever that chat is first known here — also when the answer that
  // should have brought it was lost (a phone changing its network, a settings file refused)
  $effect(() => { const b = cur; const sid = chat?.id; if (b && sid) untrack(() => placeFirst(b.id, b.workspace, sid)); });
  /** the workspace the window speaks of: the form's, the open bot's, else the first that runs */
  const tplWs = $derived(newOpen ? (newBotForm()?.workspace ?? ui.botNew?.workspace ?? null) : (data.running.some(p => p.name === curWs) ? curWs : null) ?? data.running[0]?.name ?? null);
  /** an element drawn in the window: a list shut in its drawer (600–859 px) is moved past the left edge, and what is in it is drawn there */
  const inWindow = (x: HTMLElement) => { const r = x.getBoundingClientRect(); return r.width > 0 && r.height > 0 && r.right > 0 && r.left < innerWidth && r.bottom > 0 && r.top < innerHeight; };
  /** where the focus goes back from the page: "＋" while the list is seen (its head; a phone's top bar of the list), else the button that
   *  opens the list — "☰" of the head ("＋" in the drawer shut past the edge took it before) */
  const plus = () => [...document.querySelectorAll<HTMLElement>('.new-bot')].find(inWindow) ?? [...document.querySelectorAll<HTMLElement>(':is(.bots-main, .room-main) > .top .burger')].find(inWindow) ?? null;
  function cancelNew() { forgetBotDraft(NEW_BOT); ui.botNew = null; if (ui.isPhone) ui.botView = 'list'; void tick().then(() => plus()?.focus()); }
  function newBack() { ui.botNew = null; ui.botView = 'list'; void tick().then(() => plus()?.focus()); }
  function created(b: Bot) {
    data.bots = [...data.bots.filter(x => x.id !== b.id), b];
    toast(t('bots.created', { name: b.name }));
    ui.openBot(b.id); void data.loadBots();
  }
  async function fresh(b: Bot) {
    if (!window.confirm(t('bots.freshConfirm', { name: b.name }))) return;
    await ensureChat(b, true);
  }
  async function remove(b: Bot) {
    if (!window.confirm(t('bots.deleteConfirm', { name: b.name }))) return;
    try {
      await agents.botDelete(b.id);
      data.bots = data.bots.filter(x => x.id !== b.id); ensured.delete(b.id); forgetBotDraft(b.id);
      if (ui.botSel === b.id) { if (still(b)) ui.botView = 'list'; ui.botSel = null; ui.botSub = 'chat'; }
      toast(t('bots.deleted'), 'info'); void data.loadBots();
    } catch (e) { toast(msg(e), 'bad'); }
  }
  function botMenu(el: HTMLElement, b: Bot) {
    const th = thread;
    menu.show(el, [
      // (the bot's views: one that stands as a panel takes the focus at its title, any other opens in the main area)
      { icon: 'task', label: t('bots.menu.work'), on: () => ui.showBotView('work') },
      { icon: 'settings', label: t('bots.menu.settings'), on: () => ui.showBotView('settings') },
      { icon: 'book', label: t('bots.menu.memory'), on: () => ui.showBotView('memory') },
      { sep: true },
      { icon: 'plus', label: t('bots.th.new'), disabled: !wsUp || !!threadBusy, on: () => openThread(b) },
      ...convMarks(b, th?.id ?? b.chat_session),
      // the conversation that is open: its name is the session's own, closing leaves the session in the workspace
      ...(th?.id ? [...(th.session ? [{ icon: 'edit', label: t('bots.th.rename'), on: () => actions.rename({ project: b.workspace, kind: 'session', id: th.id! }) }] : []), { icon: 'x', label: t('bots.th.close'), disabled: !!threadBusy, on: () => closeThread(b, th) }] : []),
      { icon: 'refresh', label: t('bots.menu.fresh'), disabled: !wsUp || opening === b.id, on: () => fresh(b) },
      { sep: true },
      { icon: 'trash', label: t('bots.menu.delete'), danger: true, on: () => remove(b) },
    ]);
  }
  /** A worker's state as a mark: waiting for the owner, working, done with its turn, failed, stopped */
  const workerMark = (w: SessionInfo) => (w.status === 'waiting' ? 'waiting' : w.status === 'error' || cutOff(w) ? 'failed' : w.alive && (w.status === 'working' || w.status === 'starting') ? 'working' : w.alive ? 'done' : 'off');
  /** a tick of the clock for the limits of the chosen bot's workers: moved on when what is said of one changes with time — the
   *  end of the time of a move, a reset (an hour away at most) — as the facts of a worker are (WorkerFacts.svelte) */
  let limTick = $state(0);
  $effect(() => {
    // (everything is read before the conditions: Svelte 5.57 keeps what an effect's last run read)
    void limTick; const b = cur; const list = workers; const cat = b ? data.engines[b.workspace] : undefined;
    const soon = limitsNext(list, cat, Date.now() / 1000);
    if (soon == null) return;
    const id = setTimeout(() => { limTick++; }, soon * 1000 + 300);
    return () => clearTimeout(id);
  });
  /** The limit a worker hit, by the record and the catalog of its workspace (botWorkers.ts `limitOf`), by the clock of the
   *  moment it is counted: the word for its line and what comes of it for a hover; null — none */
  function workerLimit(b: Bot, w: SessionInfo): { moving: boolean; words: string; short: string; hold?: 'off' | 'offSpend' | 'offSettings' | 'day' } | null {
    // (an adapter from before: nothing new is said — botWorkers.ts `factsOn`)
    void limTick; const cat = data.engines[b.workspace];
    if (!factsOn(cat, w)) return null;
    // (what its record says of its going on — it goes on by itself no more, the day budget puts it off — in the words of its facts, a short
    // word on the line; called off under the core's spending stop or the wait of its settings — their word first: one rule for all its
    // places, botPause.ts `offHold`)
    const oh = offHold(w);
    if (oh) return { moving: false, words: offHoldWords(oh, limitUntil(w)), short: t('pz.wk.offShort'), hold: oh === 'off' ? 'off' : oh === 'spend' ? 'offSpend' : 'offSettings' };
    if (w.waits_for === 'day_budget' && workerMark(w) === 'off') return { moving: false, words: dayWord(w), short: t('pz.wk.dayShort'), hold: 'day' };
    const l = limitOf(w, poolOf(workerOf(cat, w.agent), w.agent), Date.now() / 1000);
    return l ? { moving: l.moving, words: l.moving ? t('wk.limit.moving') : l.until != null ? whenWords('wk.limit.until', l.until) : t('wk.limit.bare'), short: t('wk.limit.short') } : null;
  }
  // where the chosen bot's workers stand (`workers_progress` of its context): read while its workspace runs, again when one of
  // them changes — not oftener than the store allows (state.svelte.ts `wantProgress`); released when the section is left, another
  // bot is chosen or the workspace stops
  const sig = $derived(workersSig(workers));
  $effect(() => { const id = curId; const s = sig; const u = wsUp; const shownTab = tab === 'bots'; if (id && u && shownTab) return data.wantProgress(id, s); });
  /** What a worker of the list does, its second line: one rule with the line over the field of the bot's chat and "Work"
   *  (workersView.ts `workerDoes`) */
  const doesOf = workerDoes;
  /** The copy a worker works in, as its line names it: its branch as the Git panel or the bot's answers have it, else its name;
   *  and whether it is gone — the Git panel's list, or the bot's answer that it removed it */
  function copyMark(b: Bot, w: SessionInfo): { branch: string; gone: boolean } | null {
    const at = copyAt(w.cwd);
    if (!at) return null;
    const v = data.copyShown(b, at);
    return { branch: v.branch, gone: v.gone };
  }
  /** The common chat just made sure of may be ahead of the bot's record: its line takes its session and state from it */
  const seen = (c: BotConv): BotConv => (c.common && !c.session && chat ? { ...c, session: chat, state: threadState(chat) } : c);
  /** What stands after the bot's name in the head: the conversation open next to the common chat; the common chat is
   *  named only when the bot has others — a bot with one chat keeps the head it had */
  const headSub = $derived(thread ? convTitle(thread) : !isWorker && tree && tree.convs.length > 1 ? t('bots.chat') : '');
  const modeWord = (b: Bot) => (b.mode === 'full' ? t('bots.mode.full') : t('bots.mode.dispatcher'));
</script>

{#snippet seg()}
  <div class="seg bots-seg" class:four={TABS.length > 3} use:wholeWords role="tablist" aria-label={t('bots.switch')}>{#each TABS as [k, l] (k)}<button role="tab" data-tab={k} class:active={tab === k} aria-selected={tab === k} onclick={() => setTab(k)}>{l}{#if k === 'flows' && flowsWait}<span class="count warn" title={t('fl.waitN', { n: flowsWait })}>{flowsWait}</span>{/if}</button>{/each}</div>
{/snippet}

{#snippet readAll()}{#if marks.bots.length}<button class="read-all" data-read-all onclick={() => marks.readAll(marks.bots)}>{t('rd.all')}</button>{/if}{/snippet}

{#snippet filters()}
  <div class="filters bot-filters">
    <button class:active={filter === 'all'} aria-pressed={filter === 'all'} data-filter="all" onclick={() => (filter = 'all')}>{t('bots.f.all')}</button>
    {#if marks.bots.length || filter === 'new'}<button class:active={filter === 'new'} aria-pressed={filter === 'new'} data-filter="new" onclick={() => (filter = 'new')}>{t('rd.filter')}{#if marks.bots.length}{' '}{marks.bots.length}{/if}</button>{/if}
    <button class:active={filter === 'waiting'} aria-pressed={filter === 'waiting'} data-filter="waiting" onclick={() => (filter = 'waiting')}>{t('bots.f.waiting')}{#if waitingAll}{' '}{waitingAll}{/if}</button>
    <button class:active={filter === 'working'} aria-pressed={filter === 'working'} data-filter="working" onclick={() => (filter = 'working')}>{t('bots.f.working')}</button>
    <!-- (a phone's list has no head of its own) -->
    {#if ui.isPhone}{@render readAll()}{/if}
  </div>
{/snippet}

{#snippet empty(big: boolean)}
  <div class="bot-empty" class:big>
    <span class="ic"><Icon name="bot" size="l" /></span>
    <b>{t('bots.empty.title')}</b>
    <span class="et">{t('bots.empty.text')}</span>
    {#if data.botsMissing}<span class="et muted">{t('bots.missing')}</span>{/if}
    <button class="primary create" disabled={data.botsMissing} onclick={create}><Icon name="plus" size="s" /> {t('bots.new')}</button>
  </div>
{/snippet}

{#snippet list()}
  {#if data.botsError}<div class="load-warning bots-err" role="alert"><span>{data.botsLoaded ? t('ux.refreshFailed') : t('bots.loadFailed')} {data.botsError}</span><button class="sm" disabled={data.botsLoading} onclick={() => data.loadBots()}>{t('common.retry')}</button></div>{/if}
  {#if roomsOn && rooms.error && !data.botsError}<div class="load-warning bots-err" role="alert" data-rooms-unread><span>{rooms.list ? t('ux.refreshFailed') : t('ux.loadFailed')} {rooms.error}</span><button class="sm" onclick={() => void rooms.read()}>{t('common.retry')}</button></div>{/if}
  {#if !data.botsLoaded && !data.botsError}<p class="muted sm" role="status" style="padding: 8px">{t('common.loading')}</p>{/if}
  {#if data.botsLoaded && !data.bots.length}
    {#if ui.isPhone}{@render empty(true)}{:else}<p class="muted sm none">{t('bots.empty.title')}</p>{/if}
  {:else if data.botsLoaded && !shown.length && !shownRooms.length}<p class="muted sm none">{t('bots.noneFiltered')}</p>{/if}
  {#each groups as g (g.ws)}
    {@const gw = g.running ? '' : wakeWords(data.wakes() ? data.wakeOf(g.ws) : null)}
    <div class="bgroup" data-ws={g.ws}>
      <div class="gh"><span class="dot" class:ok={g.running}></span><span class="gn">{g.ws}</span><span class="sp"></span><span class="gs">{g.running ? t('bots.ws.running') : t('bots.ws.stopped')}</span></div>
      <!-- the host's wake of a stopped workspace — under way, held, the last one that failed -->
      {#if gw}<div class="gw" data-group-wake={g.ws}>{gw}</div>{/if}
      <!-- the rooms of the workspace before its bots -->
      {#each g.rooms as r (r.id)}<RoomRowLine room={r} active={roomOn && !ui.roomNew && ui.roomSel === r.id} onpick={() => pickRoom(r.id)} onmenu={(el) => menuMarks(el, marks.menu(roomKey(r.id), !!r.last))} />{/each}
      {#each g.bots as b (b.id)}
        {@const s = st(b)}
        {@const on = ui.botSel === b.id && !newOpen && !roomOn}
        {@const bn = marks.ofBot(b)}
        <button class="bline" class:on class:fresh={bn > 0} data-bot={b.id} aria-expanded={on} aria-current={on && ui.botSub === 'chat' ? 'true' : undefined} onclick={() => pick(b)} oncontextmenu={(e) => { const l = botMarks(b); if (l.length) { e.preventDefault(); menuMarks(e.currentTarget as HTMLElement, l); } }}>
          <BotAvatar avatar={b.avatar} size={40} compact mark={face(b, s.kind)} live={s.kind === 'stopped' ? null : b.id} state={face(b, s.kind)} />
          <!-- the role at the right of the name — the app's role's name, or a role's own words —, the state and the mode under it: on a narrow
               list the role gives way first (an ellipsis, 40 % of the line at most), then the mode, then the name; the state and the count stay
               whole -->
          <span class="bt"><span class="bn-row"><b class="bn">{b.name}</b>{#if b.role !== b.name && !(b.role === 'custom' && data.knows('bot_templates') === true)}<span class="brole" data-bot-role={b.role} title={roleLabel(b.role)}>{roleLabel(b.role)}</span>{/if}</span><span class="bl2"><span class="bs" class:warn={s.waiting > 0}>{#if s.kind === 'quiet' || s.kind === 'stopped'}<span class="dot"></span>{/if}{botStateText(s)}</span><span class="bmode" data-bot-mode={b.mode}>{' · '}{modeWord(b)}</span>{#if jobsOn}{@const js = summaryOf(b)}{#if js}<span class="bjobs" data-bot-jobs={js.count}>{' · '}{jobsCount(js.count)}{#if js.next}{' · '}{soonWords(js.next)}{/if}</span>{/if}{/if}</span></span>
          {#if s.kind === 'waiting' && s.working}<span class="also" title={t('bots.st.working', { n: s.working })}><span class="dot working"></span>{s.working}</span>{/if}
          <!-- the bot's calls the owner has not opened yet — a bell and their number -->
          {#if calls.ofBot(b.id)}{@const cn = calls.ofBot(b.id)}<span class="call-mk bcall" data-called={cn} title={t('rq.call.botMark', { n: cn })}><Icon name="bell" size="s" /><span aria-hidden="true">{cn}</span><span class="vh">{t('rq.call.botMark', { n: cn })}</span></span>{/if}
          <!-- (its chats stand under it once it is chosen, each with its own) -->
          {#if bn && !(on && tree)}<Unseen n={bn} />{/if}
          {#if !on}<Icon name="chevronRight" size="s" />{/if}
        </button>
        {#if on && tree}
          <!-- the bot's conversations: the common chat, then the ones opened next to it, each with its state in one word and
               the workers it started under it; one line each — a long title is cut, the state stays whole -->
          <div class="subs" data-convs={tree.convs.length}>
            {#each tree.convs as c0 (c0.id ?? 'chat')}
              {@const c = seen(c0)}
              {@const sub = c.common ? 'chat' : c.id!}
              {@const title = convTitle(c)}
              {@const word = threadWord(c.state, c.session)}
              {@const ibw = convInbox(b, c.id)}
              {@const nx = convNext(c.session)}
              <!-- one the bot opened itself — its icon is the bot's, from where in its hint; under it its first turn while it has not reached the
                   engine. (The one he has for a workflow has the workflow's icon and its name) -->
              {@const ob = !c.common ? threadsOf(b).find(x => x.session === c.id) ?? null : null}
              {@const obw = ob?.by === 'bot' ? openedByWords(b, ob.from) : ''}
              {@const fw = firstWords(ob)}
              {@const n = c.id ? marks.n(chatKey(b.workspace, c.id)) : 0}
              <div class="crow" class:on={ui.botSub === sub} data-conv={sub} data-state={c.state} data-opened-by={obw ? 'bot' : undefined}>
                <button class="bsub conv" class:on={ui.botSub === sub} class:fresh={n > 0} data-bot-sub={sub} aria-current={ui.botSub === sub ? 'true' : undefined} title={`${c.session ? `${title} · ${ago(activity(c.session))}` : title}${obw ? ` · ${obw}` : ''}${ibw ? ` · ${ibw.words}` : ''}${nx ? ` · ${nx}` : ''}`} onclick={() => pickSub(b, sub)} oncontextmenu={(e) => { const l = convMarks(b, c.id); if (l.length) { e.preventDefault(); menuMarks(e.currentTarget as HTMLElement, l); } }}>
                  <Icon name={c.common ? 'home' : ob?.kind === 'flow' ? 'fork' : obw ? 'bot' : 'chat'} size="s" /><span class="t">{title}</span>{#if obw}<span class="vh" data-opened-words>{obw}</span>{/if}{#if word && !(n && c.state === 'idle')}<span class="stw {c.state}">{word}</span>{/if}{#if nx}<span class="anx" data-conv-account-next={accountNextOf(c.session)?.why} title={nx}><span class="vh">{nx}</span><Icon name="key" size="s" /></span>{/if}{#if ibw}<span class="ibw" class:bad={ibw.failed > 0} data-conv-inbox={ibw.words} title={ibw.words}><span class="vh">{ibw.words}</span>{#if ibw.queued}<Icon name="inbox" size="s" /><span aria-hidden="true">{ibw.queued}</span>{/if}{#if ibw.failed}<Icon name="alert" size="s" /><span aria-hidden="true">{ibw.failed}</span>{/if}</span>{/if}{#if c.id && calls.of(b.workspace, c.id)}<span class="call-mk" data-called title={t('rq.call.mark')}><span class="vh">{t('rq.call.mark')}</span><Icon name="bell" size="s" /></span>{/if}{#if n}<Unseen {n} />{/if}
                </button>
                {#if !c.common}<button class="icon xs ghost th-close" data-thread-close={c.id} aria-label={t('bots.th.closeNamed', { title })} title={t('bots.th.close')} disabled={!!threadBusy} onclick={() => closeThread(b, c)}><Icon name="x" size="s" /></button>{/if}
              </div>
              {#if fw}<div class="ob-first {firstTone(ob?.first)}" data-first={ob?.first} data-first-why={ob?.first_why}>{fw}</div>{/if}
              {#if !c.common && threadErr[sub]}{@render refusal(threadErr[sub], () => (threadErr = { ...threadErr, [sub]: '' }), sub)}{/if}
              <!-- its open tasks, a step deeper, each with the workers linked to it a step deeper still; then its other workers -->
              {@render taskRows(b, sub)}
              {@render workerRows(b, c.workers.filter(w => !placed.taken.has(w.id)), sub, 1, sub)}
            {/each}
            <!-- the last read of the tasks failed: the service's words, and the time of the list shown -->
            {#if copy?.supported && copy.failed}<div class="it-warn" role="status" data-items-failed>{t('item.failed', { why: copy.failed })} {copy.at ? t('item.failedAt', { when: when(copy.at) }) : t('item.failedNever')}</div>{/if}
            <button class="bsub add" data-thread-new disabled={!wsUp || !!threadBusy} title={t('bots.th.new')} aria-label={t('bots.th.new')} onclick={() => openThread(b)}><Icon name="plus" size="s" /><span class="t">{threadBusy === b.id ? t('bots.th.opening') : t('bots.th.add')}</span></button>
            {#if listErr[b.id]}{@render refusal(listErr[b.id], () => (listErr = { ...listErr, [b.id]: '' }), 'list')}{/if}
            <!-- what the bot has going in the rooms: its tasks and its workers, a worker opens as everywhere, a task — its card -->
            {#if roomWorkers.length || placed.under.has('rooms')}
              <div class="orph" data-from-rooms>{t('rm.workers')}</div>
              {@render taskRows(b, 'rooms')}
              {@render workerRows(b, roomWorkers, 'rooms', 0)}
            {/if}
            {#if tree.orphans.some(w => !placed.taken.has(w.id) && !roomWorkers.includes(w))}
              <div class="orph" title={t('bots.th.orphansHint')}>{t('bots.th.orphans')}</div>
              {@render workerRows(b, tree.orphans.filter(w => !placed.taken.has(w.id) && !roomWorkers.includes(w)), 'orphans', 0)}
            {/if}
          </div>
        {/if}
      {/each}
    </div>
  {/each}
{/snippet}

<!-- the open tasks of a conversation (`of` — its key), or of the rooms, each with the workers linked to it a step deeper -->
{#snippet taskRows(b: Bot, of: string)}
  {#each placed.under.get(of) ?? [] as x (`${copy?.epoch ?? ''}:${x.item.n}`)}
    {@const it = x.item}
    <div class="irow" class:on={cardN === it.n} data-item={it.n} data-status={it.status} data-item-of={of}>
      <button class="bsub item" class:deep={of !== 'rooms'} aria-current={cardN === it.n ? 'true' : undefined} title={`${t('item.no', { n: it.n })} · ${it.title}`} onclick={() => openItem(b, it)}>
        <Icon name="task" size="s" /><span class="t">{it.title}</span><span class="stw {it.status}">{t(statusKey(it.status))}</span>
      </button>
    </div>
    {@render workerRows(b, x.workers, `item:${it.n}`, of === 'rooms' ? 1 : 2, of)}
  {/each}
{/snippet}

<!-- `depth` — 0: under the caption of the closed conversations, of the rooms; 1: under a conversation (`by` — it), under a task of the rooms; 2: under a task of a conversation -->
{#snippet workerRows(b: Bot, list: SessionInfo[], key: string, depth: 0 | 1 | 2, by?: string)}
  {@const deep = depth === 1}
  {@const deeper = depth === 2}
  {#each allWorkers[key] ? list : list.slice(0, WORKERS_SHOWN) as w (w.id)}
    {@const m = workerMark(w)}
    {@const lim = workerLimit(b, w)}
    {@const cp = copyMark(b, w)}
    {@const plan = data.progressOf(b.id, w.id)?.plan}
    {@const does = doesOf(b, w)}
    <button class="bsub" class:deep class:deeper class:on={ui.botSub === w.id} class:two-line={!!does} data-bot-sub={w.id} data-by={depth ? by : undefined} data-item={key.startsWith('item:') ? key.slice(5) : undefined} onclick={() => pickSub(b, w.id)}>
      <span class="wm {m}">{#if m === 'done'}<Icon name="check" size="s" />{:else if m === 'failed'}<Icon name="alert" size="s" />{:else}<span class="dot {m === 'off' ? '' : m}"></span>{/if}</span>
      <!-- (the engine and what of the limit are in the name of the line's button too — a touch and a screen reader have no
           hover) -->
      <span class="eng av {w.agent}" title={engineTitle(w.agent)} data-worker-engine={w.agent}><Icon name={engineIcon(w.agent)} size="s" /><span class="vh">{engineTitle(w.agent)}</span></span>
      <span class="t mono">{w.label || w.title}</span>
      <!-- (the copy it works in — a mark, its branch on a hover and in the button's name; how far along its plan is) -->
      {#if cp}{@const cw = t(cp.gone ? 'wc.inGone' : 'wc.in', { title: cp.branch })}<span class="cpm" title={cw} data-worker-copy-mark={cp.branch} data-copy-gone={cp.gone ? 'true' : undefined}><Icon name="git" size="s" /><span class="vh">{cw}</span></span>{/if}
      {#if plan}<span class="pl num" data-worker-plan={`${plan.done}/${plan.total}`}><span aria-hidden="true">{plan.done}/{plan.total}</span><span class="vh">{t('wp.short', { done: plan.done, total: plan.total })}</span></span>{/if}
      {#if lim}<span class="lim" title={lim.words} data-worker-limit={lim.hold ? undefined : lim.moving ? 'moving' : 'stands'} data-worker-hold={lim.hold}><span aria-hidden="true">{lim.short}</span><span class="vh">{lim.words}</span></span>{/if}
      <span class="tm">{ago(activity(w))}</span>
      {#if does}<span class="wdoes" class:ask={does.kind === 'ask'} data-worker-does={does.kind} title={does.title}><span aria-hidden="true">{does.text}</span><span class="vh">{does.title}</span></span>{/if}
    </button>
  {/each}
  {#if list.length > WORKERS_SHOWN}<button class="sess-more" class:deep class:deeper onclick={() => (allWorkers[key] = !allWorkers[key])}>{allWorkers[key] ? t('panel.less') : t('panel.more', { n: list.length - WORKERS_SHOWN })}</button>{/if}
{/snippet}

<!-- a refusal of the service, in its own words, at what it is about: a conversation's line, or the bot's list of them -->
{#snippet refusal(text: string, hide: () => void, about: string)}
  <div class="th-err" role="alert" data-refusal={about}><span>{text}</span><button class="icon xs ghost" aria-label={t('common.close')} onclick={hide}><Icon name="x" size="s" /></button></div>
{/snippet}

{#snippet banners()}
  <!-- over the conversation — where the owner is when he opens or closes one from the menu of the head, and the only place a phone and
       a narrow window show (their list is another screen, or a drawer that is shut): that a conversation is being opened; what the
       service said when it did not open one, or closed one with the workspace's settings lagging (the words that stand under the bot's
       list); what it said when this conversation was not closed, or was opened with its settings lagging (the words at its line) -->
  {#if cur}
    {#if threadBusy === cur.id}<div class="th-wait" role="status" data-thread-opening><span class="spin"></span><span>{t('bots.th.openingOne')}</span></div>{/if}
    {#if listErr[cur.id]}{@const bid = cur.id}<div class="load-warning th-note" role="alert" data-refusal-open="list"><span>{listErr[bid]}</span><button class="icon sm ghost" aria-label={t('common.close')} onclick={() => (listErr = { ...listErr, [bid]: '' })}><Icon name="x" size="s" /></button></div>{/if}
    {#if thread?.id && threadErr[thread.id]}{@const tid = thread.id}<div class="load-warning th-note" role="alert" data-refusal-open={tid}><span>{threadErr[tid]}</span><button class="icon sm ghost" aria-label={t('common.close')} onclick={() => (threadErr = { ...threadErr, [tid]: '' })}><Icon name="x" size="s" /></button></div>{/if}
  {/if}
{/snippet}

{#snippet downLead()}
  {@render banners()}
  {#if cur}
    <div class="ws-down" class:kbd={ui.kbd} data-ws-down={cur.workspace}>
      <div class="wd-row"><Icon name="moon" size="s" /><b class="wd-t">{downTitle}</b>{#if data.project(cur.workspace)?.status !== 'running'}<button class="sm wd-start" data-ws-start aria-disabled={data.startingOf(cur.workspace) || undefined} onclick={() => { if (!data.startingOf(cur!.workspace)) void actions.startWorkspace(cur!.workspace); }}><Icon name="play" size="s" /> {data.startingOf(cur.workspace) ? t('ask.starting') : t('ask.start')}</button>{/if}</div>
      {#if !downShut}<span class="wd-x">{t('ib.down.text')}</span>{/if}
      <WakeSwitch ws={cur.workspace} compact />
    </div>
  {/if}
{/snippet}

<!-- the buttons of a view of the bot at the end of the row: "Read again" of "Work" and "Memory" -->
{#snippet viewTools()}
  {#if ui.botMain === 'work' || ui.botMain === 'memory'}<button class="icon xs ghost vtool" data-bot-reload title={t('bots.memReload')} aria-label={t('bots.memReload')} disabled={rd?.loading} onclick={() => reload(ui.botMain as BotView)}><Icon name="refresh" size="s" /></button>{/if}
{/snippet}

<!-- a view of the bot in the main area, over the conversation; the portrait over "Work" only while "Memory" is not on the screen -->
{#snippet mainView()}
  {#if cur && rd && ui.botMain !== 'chat'}
    {@const v = ui.botMain}
    <div class="bots-side bot-view" data-bot-pane={v} data-pane-body>{#key cur.id}<BotSide bot={cur} tab={v} reader={rd} thread={panelThread} portrait={v === 'memory' || (v === 'work' && !memoryShown)} />{/key}</div>
  {/if}
{/snippet}

{#snippet bare()}
  {@const items = [{ key: 'chat', label: t('agents.tabChat'), icon: VIEW_ICON.chat }, ...botTabs]}
  {@const sel = ui.botMain}
  {@const row = items.length > 1}
  <div class="vpane">
    {#if row}<div class="tabs vrow"><ViewTabs {items} {sel} onpick={(k) => pickMain(k === 'chat' ? null : k)} label={t('bots.v.row')} uid="{uid}-v" panelOf={(k) => (k === 'chat' ? `${uid}-v-conv` : `${uid}-v-view`)} /><span class="sp"></span>{#if sel !== 'chat'}{@render viewTools()}{/if}</div>{/if}
    <div class="vstack">
      <div class="vconv" class:off={sel !== 'chat'} id="{uid}-v-conv" role={row ? 'tabpanel' : undefined} aria-labelledby={row ? `${uid}-v-chat` : undefined}>
        {@render banners()}
        {#if cur}
          {#if thread && thread.state === 'missing'}
            <!-- the record names a session the workspace's list does not have (state.svelte.ts `watchThreads`): said as that,
                 not as "removed" — the list may be cut. The close it offers asks first, like any other, and is not promised:
                 the service asks the workspace about the session, and refuses when it is there and busy or cannot be asked —
                 its words stand over this very screen (`threadErr`, above) -->
            <div class="empty bot-wait" data-thread-missing={thread.id}><span class="ic"><Icon name="alert" size="l" /></span><b>{t('bots.th.missingTitle')}</b><span class="et">{t('bots.th.missingText', { ws: cur.workspace })}</span><button class="sm primary" disabled={!!threadBusy} onclick={() => closeThread(cur!, thread!)}>{t('bots.th.close')}</button></div>
          {:else if !wsUp}
            <div class="empty bot-wait"><span class="ic"><Icon name="alert" size="l" /></span><b>{t('bots.st.stopped')}</b><span class="et">{t('bots.chatStopped', { ws: cur.workspace })}</span></div>
          {:else if thread}
            <!-- opened a moment ago: the tree has not brought its session yet -->
            <div class="empty bot-wait" role="status"><span class="spin"></span><span>{t('bots.th.openingOne')}</span></div>
          {:else if chatErr[cur.id]}
            <div class="empty bot-wait" role="alert"><span class="ic"><Icon name="alert" size="l" /></span><b>{t('bots.chatFailed')}</b><span class="et">{chatErr[cur.id]}</span><button class="sm primary" disabled={opening === cur.id} onclick={() => ensureChat(cur!)}>{t('common.retry')}</button></div>
          {:else}
            <div class="empty bot-wait" role="status"><span class="spin"></span><span>{t('bots.chatOpening')}</span></div>
          {/if}
        {/if}
      </div>
      {#if sel !== 'chat'}<div class="vover" id="{uid}-v-view" role="tabpanel" aria-labelledby="{uid}-v-{sel}">{@render mainView()}</div>{/if}
    </div>
  </div>
{/snippet}

{#snippet routinesHead()}<div class="title"><h1>{t('sec.bots')}</h1></div>{@render seg()}{/snippet}

<div class="bots" data-tab={tab} style="display: contents">
{#if tab === 'bots'}
  {#if !ui.isPhone}
    <aside class="panel bots-panel" bind:this={listEl}>
      <div class="p-head"><h2>{t('sec.bots')}</h2>{@render readAll()}<button class="icon sm ghost new-bot" aria-label={addName} data-tip={addName} aria-pressed={newOpen || newRoomOpen || undefined} aria-haspopup={roomsOn ? 'menu' : undefined} disabled={data.botsMissing} onclick={add}><Icon name="plus" />{#if newDirty}<span class="unsaved" aria-hidden="true" data-unsaved></span>{/if}</button></div>
      <div class="p-tools">{@render seg()}{@render filters()}</div>
      <div class="p-body">{@render list()}</div>
    </aside>
  {/if}

  <div class="bots-stage" bind:this={stageEl} data-bots-stage>
  {#if roomShown}
    <!-- a room, or the form of a new one, in the place of the bot; what stands beside the room and over it is the room's -->
    {#if !roomsPart}
      <main class="main bots-main" data-room-part>
        <div class="top bot-head">{#if ui.isPhone}<button class="icon ghost back" aria-label={t('bots.back')} title={t('bots.back')} onclick={() => ui.leaveRoom()}><Icon name="chevronLeft" /></button>{:else}<button class="icon ghost burger" aria-label={t('bots.openList')} title={t('bots.openList')} aria-expanded={ui.popen} onclick={() => (ui.popen = !ui.popen)}><Icon name="menu" /></button>{/if}<div class="bh"><b class="bn">{newRoomOpen ? '' : rooms.one(ui.roomSel)?.name ?? ''}</b></div></div>
        <div class="content bots-content">{#if roomErr}<div class="load-warning" role="alert"><span>{t('rm.failed', { why: roomErr })}</span><button class="sm" onclick={() => location.reload()}>{t('upd.reload')}</button></div>{:else}<div class="empty bot-wait" role="status"><span class="spin"></span><span>{t('common.loading')}</span></div>{/if}</div>
      </main>
    {:else if ui.roomNew}<roomsPart.RoomForm workspace={ui.roomNew.workspace} oncancel={cancelRoom} ondone={(id) => ui.openRoom(id)} />
    {:else if ui.roomSel}{#key ui.roomSel}<roomsPart.RoomView id={ui.roomSel} {avail} onback={ui.isPhone ? () => ui.leaveRoom() : undefined} />{/key}{/if}
  {:else}
  <main class="main bots-main">
    {#if newOpen && ui.botNew}
      <!-- the page "New bot": its title in the head, the form, its line "Cancel" · "Create a bot" held at the bottom -->
      <div class="top bot-new-head">
        {#if ui.isPhone}<button class="icon ghost back" aria-label={t('bots.back')} title={t('bots.back')} onclick={newBack}><Icon name="chevronLeft" /></button>
        {:else}<button class="icon ghost burger" aria-label={t('bots.openList')} title={t('bots.openList')} aria-expanded={ui.popen} onclick={() => (ui.popen = !ui.popen)}><Icon name="menu" /></button>{/if}
        <h1 class="bn-title" id="{uid}-new">{t('bots.newTitle')}</h1>
      </div>
      <div class="content bot-new-body" data-bot-new role="region" aria-labelledby="{uid}-new">
        {#key ui.botNew}<BotForm workspace={ui.botNew.workspace} template={ui.botNew.template} press={ui.botNew.press} onbrowse={() => (tplOpen = true)} oncancel={cancelNew} ondone={created} />{/key}
      </div>
    {:else if phoneList}
      <div class="top bots-top">{@render seg()}<button class="icon ghost new-bot" aria-label={addName} aria-haspopup={roomsOn ? 'menu' : undefined} disabled={data.botsMissing} onclick={add}><Icon name="plus" />{#if newDirty}<span class="unsaved" aria-hidden="true" data-unsaved></span>{/if}</button></div>
      <!-- a tabletop: the list above the fold; the switch, "＋" and the filters under it, on the lower half (app.css) -->
      <div class="content bots-phone-list">{#if data.bots.length && fold.span !== 'tabletop'}{@render filters()}{/if}{@render list()}</div>
      {#if data.bots.length && fold.span === 'tabletop'}<div class="bots-lower" data-bots-lower>{@render filters()}</div>{/if}
    {:else if cur && curSt}
      <div class="top bot-head" data-head-bot={cur.id}>
        {#if !ui.isPhone}<button class="icon ghost burger" aria-label={t('bots.openList')} title={t('bots.openList')} aria-expanded={ui.popen} onclick={() => (ui.popen = !ui.popen)}><Icon name="menu" /></button>{/if}
        {#if ui.isPhone}<button class="icon ghost back" aria-label={t('bots.back')} title={t('bots.back')} onclick={() => (ui.botView = 'list')}><Icon name="chevronLeft" /></button>{/if}
        <BotAvatar avatar={cur.avatar} size={40} compact mark={face(cur, curSt.kind)} live={curSt.kind === 'stopped' ? null : cur.id} state={face(cur, curSt.kind)} amp={0.2} />
        <div class="bh" title={`${cur.name}${headSub ? ` › ${headSub}` : ''} · ${cur.workspace}`}><b class="bn">{cur.name}{#if headSub}<span class="bn-sub" data-head-conv={thread?.id ?? 'chat'}>{' › '}{headSub}</span>{/if}</b><span class="bsub-line"><span class="ws">{cur.workspace}</span> · {modeWord(cur)} · <span class:warn={curSt.waiting > 0}>{botStateText(curSt)}</span></span></div>
        <span class="sp"></span>
        <span class="chip mono head-chip" title={t('bots.f.model')}>{(open?.model || cur.model || t('rt.modelDefault')).replace(/^claude-/, '')}</span>
        <span class="chip head-chip"><Icon name="shield" size="s" /> {cur.mode === 'full' ? t('bots.modeChip.full') : t('bots.modeChip.dispatcher')}</span>
        <!-- "Panels next to the conversation": what is pinned beside the conversation — only where a panel may stand: none where no
             panel stands at all, nor where the main area is narrower than the narrowest panel needs -->
        {#if !noPanes && panesMay(viewList, avail, viewport.side)}<button class="icon sm ghost bot-panes" data-bot-panes title={t('bots.panes')} aria-label={t('bots.panes')} aria-haspopup="menu" onclick={(e) => { e.stopPropagation(); panesMenu(e.currentTarget as HTMLElement); }}><Icon name="panel" /></button>{/if}
        <button class="icon sm ghost bot-menu" aria-label={t('sec.more')} title={t('sec.more')} aria-haspopup="menu" onclick={(e) => { e.stopPropagation(); botMenu(e.currentTarget as HTMLElement, cur!); }}><Icon name="more" /></button>
      </div>
      <div class="content bots-content">
        {#if open}
          <div class="thread"><div class="t-body">{#key `${cur.workspace}:${open.id}`}<SessionPane project={cur.workspace} id={open.id} kind="session" cwd={open.cwd} hide={[...(isWorker ? [] : ['cli', 'shell', 'git']), ...(docked.includes('files') ? ['files'] : [])]} onchange={() => { if (!data.hubLive) data.loadWs(); }} views={{ items: botTabs, sel: mainSel, pick: pickMain, label: t('bots.v.row'), body: mainView, lead: banners, tools: viewTools }} />{/key}</div></div>
        {:else if downConv && !(thread && thread.state === 'missing')}
          <!-- the workspace takes no message — the conversation all the same (the feed the device keeps), and over it what the owner can do:
               write (the message waits in the host's inbox; whether the host wakes the workspace, the composer says), start the workspace,
               switch "wake on a message"; with the phone's keyboard open it folds away -->
          <div class="thread"><div class="t-body">{#key `${cur.workspace}:${downConv}`}<SessionPane project={cur.workspace} id={downConv} kind="session" cwd="" hide={['cli', 'shell', 'files', 'git']} views={{ items: botTabs, sel: mainSel, pick: pickMain, label: t('bots.v.row'), body: mainView, lead: downLead, tools: viewTools }} />{/key}</div></div>
        {:else}
          <!-- no pane to stand in (the record names a conversation the workspace lacks, the workspace is stopped, a conversation is
               being opened or was refused): the same row and the same place, the state where the conversation would be -->
          {@render bare()}
        {/if}
      </div>
    {:else if data.botsLoaded && !data.bots.length}
      <div class="top bots-top-empty"><button class="icon ghost burger" aria-label={t('bots.openList')} onclick={() => (ui.popen = !ui.popen)}><Icon name="menu" /></button></div>
      <div class="content bots-content">{@render empty(true)}</div>
    {:else}
      <div class="top bots-top-empty"><button class="icon ghost burger" aria-label={t('bots.openList')} onclick={() => (ui.popen = !ui.popen)}><Icon name="menu" /></button></div>
      <div class="content bots-content"><div class="empty bot-wait">{#if data.botsLoaded}<span class="ic"><Icon name="bot" size="l" /></span><b>{t('bots.pick')}</b><span class="et">{t('bots.pickHint')}</span>{:else}<span class="spin"></span><span>{t('common.loading')}</span>{/if}</div></div>
    {/if}
  </main>
  {/if}

  <!-- the panels beside the conversation: the pinned views that fit, in the row's order; each as wide as the layout makes it until
       "wider" or "narrower" is pressed -->
  {#if cur && rd && !phoneList && !newOpen}
    {#each docked as v (v)}
      {@const w = widthOf(v)}
      {@const room = roomOf(v)}
      {@const name = paneTitle(v)}
      <aside class="bots-side bot-dock" data-bot-pane={v} data-docked data-w={w || undefined} data-lit={lit === v || undefined} aria-labelledby="{uid}-p-{v}" style={w ? `flex: 0 0 ${w}px; max-width: none` : `--basis: ${PANE[v].basis}px; --grow: ${PANE[v].grow}; --max: ${PANE[v].max}px`}>
        <div class="dock-head">
          <h2 id="{uid}-p-{v}" tabindex="-1" data-pane-title>{name}{#if v === 'settings' && settingsDirty}<span class="unsaved" data-unsaved title={t('bf.unsaved')}><span class="vh">{t('bf.unsaved')}</span></span>{/if}</h2>
          <span class="sp"></span>
          {#if v === 'work' || v === 'memory'}<button class="icon sm ghost" data-bot-reload title={t('bots.memReload')} aria-label={t('bots.memReload')} disabled={rd.loading} onclick={() => reload(v)}><Icon name="refresh" size="s" /></button>{/if}
          <button class="icon sm ghost" data-pane-wider title={t('bots.pane.widerShort')} aria-label={t('bots.pane.wider', { name })} disabled={!!w && w >= room} onclick={() => paneStep(v, 1)}><Icon name="chevronLeft" size="s" /></button>
          <button class="icon sm ghost" data-pane-narrower title={t('bots.pane.narrowerShort')} aria-label={t('bots.pane.narrower', { name })} disabled={!!w && w <= PANE_MIN} onclick={() => paneStep(v, -1)}><Icon name="chevronRight" size="s" /></button>
          <button class="icon sm ghost" data-pane-unpin title={t('bots.pane.unpinShort')} aria-label={t('bots.pane.unpin', { name })} onclick={() => ui.pinBotPane(v, false, true)}><Icon name="x" size="s" /></button>
        </div>
        <div class="dock-body" data-pane-body>
          {#if v === 'files'}{#if open}{#key `${cur.workspace}:${open.id}`}<WsFiles project={cur.workspace} root={open.cwd} id={open.id} />{/key}{/if}
          {:else}{#key cur.id}<BotSide bot={cur} tab={v} reader={rd} thread={panelThread} portrait={v === 'memory' || (v === 'work' && !memoryShown)} />{/key}{/if}
        </div>
      </aside>
    {/each}
  {/if}
  </div>
{:else if tab === 'flows'}
  {#if FlowPage}<FlowPage head={routinesHead} />
  {:else}
    <main class="main flows-main"><div class="top rt-top in-bots"><button class="icon ghost burger" aria-label={t('nav.sections')} onclick={() => (ui.popen = !ui.popen)}><Icon name="menu" /></button>{@render routinesHead()}</div>
      <div class="content page">{#if flowErr}<div class="load-warning" role="alert"><span>{t('fl.lazyFailed', { why: flowErr })}</span><button class="sm" onclick={() => location.reload()}>{t('upd.reload')}</button></div>{:else}<p class="muted sm" role="status">{t('common.loading')}</p>{/if}</div></main>
  {/if}
{:else}
  <Routines group={tab === 'tasks' ? 'tasks' : 'roles'} head={routinesHead} />
{/if}
{#if tplOpen && tab === 'bots'}<BotTemplates workspace={tplWs} start={newOpen ? (newBotForm()?.template || null) : null} onuse={newForm} onclose={tplShut} />{/if}
</div>

<style>
  /* ---- the list */
  .bots-seg { flex: none; }
  .bots-panel .bots-seg { display: flex; width: 100%; }
  .bots-panel .bots-seg button, .bots-top .bots-seg button { flex: 1 1 0; min-width: 0; padding: 0 8px; }
  /* …and with "Workflows" each is as wide as its word: in equal shares two of the four words were cut on a phone, and in the list of a laptop too. The number of
     what waits stands beside the word */
  :is(.bots-panel, .bots-top) .bots-seg.four { min-width: 0; } :is(.bots-panel, .bots-top) .bots-seg.four button { flex: 1 1 auto; padding: 0 4px; gap: 3px; }
  .bots-seg .count { flex: none; min-width: 16px; height: 16px; padding: 0 4px; font-size: 10.5px; line-height: 16px; }
  .bots-seg:global(.four.tight) { gap: 1px; padding: 2px; } .bots-seg:global(.four.tight) button { font-size: 11px; letter-spacing: -.01em; padding: 0 2px !important; gap: 2px; min-width: 0 !important; }
  .bot-filters { padding: 0 2px; }
  .none { padding: 8px 10px; margin: 0; }
  /* (one column no wider than the list: a role or a worker's line that does not fit gives way — an ellipsis —) */
  .bgroup { margin: 4px 0 8px; display: grid; grid-template-columns: minmax(0, 1fr); gap: 2px; }
  .gh { display: flex; align-items: center; gap: 8px; min-height: 30px; padding: 4px 6px 2px; font-weight: 600; color: var(--fg-2); }
  .gh .gn { min-width: 0; overflow-wrap: anywhere; }
  .gh .gs { flex: none; font-weight: 400; font-size: 12px; color: var(--fg-3); }
  /* the wake of a stopped workspace under its name; a conversation's records of the host's inbox in its line, whole; the head over a
     conversation whose workspace takes no message */
  .gw { padding: 0 6px 2px 22px; font-size: 12px; line-height: 1.35; color: var(--info-text, var(--info)); overflow-wrap: anywhere; }
  .ibw { flex: none; display: inline-flex; align-items: center; gap: 3px; font-size: 11.5px; color: var(--fg-3); white-space: nowrap; }
  .ibw.bad > :global(svg:last-of-type) { color: var(--bad); }
  /* a conversation that takes the bot's new sign-in later: a key, the words in the line's title and for a screen reader */
  .anx { flex: none; display: inline-flex; align-items: center; color: var(--info-text, var(--info)); }
  /* the bot called the owner here, and the conversation has not been opened since */
  .call-mk { flex: none; display: inline-flex; align-items: center; color: var(--accent); }
  .call-mk.bcall { gap: 3px; font-size: 12px; font-weight: 600; }
  /* the first turn of a conversation the bot opened, while it has not reached the engine — a line under its own, under its title */
  .ob-first { padding: 0 8px 3px 46px; font-size: 11.5px; line-height: 1.35; color: var(--fg-3); overflow-wrap: anywhere; }
  .ob-first.warn { color: var(--warn-text, var(--warn)); } .ob-first.bad { color: var(--bad); }
  .ws-down { flex: none; display: flex; flex-direction: column; gap: 4px; margin-bottom: 6px; padding: 8px 10px; border: 1px solid var(--line-1); border-radius: var(--r-2); background: var(--bg-2); min-width: 0; }
  .ws-down .wd-row { display: flex; align-items: center; flex-wrap: wrap; gap: 6px 8px; min-width: 0; }
  .ws-down .wd-row > :global(svg) { flex: none; color: var(--info-text, var(--info)); }
  .ws-down .wd-t { flex: 1 1 180px; min-width: 0; font-size: 13px; overflow-wrap: anywhere; }
  .ws-down .wd-start { flex: none; }
  .ws-down .wd-start[aria-disabled="true"] { opacity: .55; cursor: not-allowed; }
  .ws-down .wd-x { font-size: 12px; line-height: 1.4; color: var(--fg-2); overflow-wrap: anywhere; }
  /* the phone's keyboard is open: the conversation and its composer are what the screen has room for */
  .ws-down.kbd { display: none; }
  @media (any-pointer: coarse), (max-width: 599px) { .ws-down .wd-start { min-height: 44px; } }
  .bline { display: flex; align-items: center; justify-content: flex-start; gap: 10px; width: 100%; height: auto; min-height: 48px; padding: 7px 8px; border: 1px solid transparent; border-radius: var(--r-2); background: transparent; color: var(--fg-1); text-align: left; white-space: normal; --ring: var(--bg-1); }
  .bline:hover { background: var(--bg-3); border-color: transparent; --ring: var(--bg-3); }
  .bline.on { background: var(--bg-3); box-shadow: inset 0 0 0 1px var(--line-2); --ring: var(--bg-3); }
  .bt { flex: 1 1 auto; min-width: 0; display: flex; flex-direction: column; gap: 1px; }
  .bn { font-weight: 600; font-size: 13.5px; line-height: 1.3; overflow-wrap: anywhere; min-width: 0; }
  /* the name and the role in a line: the role gives way first — it shrinks a thousand times faster, down to an ellipsis —, 40 % of the line
     at most, but never less than a role of the app's needs (7em: "Coordinator" whole in a list of 260–320 px) */
  .bn-row { display: flex; align-items: baseline; gap: 8px; min-width: 0; }
  .bn-row .bn { flex: 1 1 auto; }
  .brole { flex: 0 1000 auto; min-width: 2.6em; max-width: max(40%, 7em); overflow: hidden; text-overflow: ellipsis; white-space: nowrap; font-size: 11.5px; color: var(--fg-3); }
  .bs { display: flex; align-items: center; gap: 6px; font-size: 12px; color: var(--fg-3); overflow-wrap: anywhere; min-width: 0; }
  /* the second line: the state — whole, it may wrap —, then the mode, which gives way first */
  .bl2 { display: flex; align-items: center; min-width: 0; }
  .bl2 > .bs { flex: 0 1 auto; }
  /* the bot's jobs and how soon: the first to give way on a narrow list — before the role, the mode and the name */
  .bjobs { flex: 0 1000000000 auto; min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: pre; font-size: 12px; color: var(--fg-3); }
  .bmode { flex: 0 1000 auto; min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: pre; font-size: 12px; color: var(--fg-3); }
  .bs.warn { color: var(--warn-text, var(--warn)); }
  .also { flex: none; display: inline-flex; align-items: center; gap: 5px; font-size: 12px; color: var(--fg-3); }
  .bline > :global(svg) { flex: none; color: var(--fg-3); }
  .subs { display: grid; grid-template-columns: minmax(0, 1fr); gap: 1px; margin: 2px 0 6px; }
  .bsub { display: flex; align-items: center; justify-content: flex-start; gap: 8px; width: 100%; height: auto; min-height: 30px; padding: 4px 8px 4px 24px; border: 0; border-radius: var(--r-1); background: transparent; color: var(--fg-2); font-size: 12.5px; text-align: left; white-space: normal; }
  .bsub:hover { background: var(--bg-3); }
  .bsub.on { background: var(--accent-soft); color: var(--fg-1); }
  .bsub .t { flex: 1 1 auto; min-width: 0; overflow-wrap: anywhere; overflow: hidden; display: -webkit-box; -webkit-line-clamp: 2; line-clamp: 2; -webkit-box-orient: vertical; line-height: 1.35; }
  .bsub .t.mono { font-size: 12px; }
  .bsub .tm { flex: none; font-size: 11.5px; color: var(--fg-3); }
  .bsub > :global(svg) { flex: none; color: var(--fg-3); }
  .bsub .wm { flex: none; width: 14px; display: inline-grid; place-items: center; color: var(--fg-3); }
  .bsub .wm.done { color: var(--ok); } .bsub .wm.failed { color: var(--bad); }
  .bsub .eng { width: 18px; height: 18px; border-radius: 6px; }
  /* a worker that hit its limit: the word, whole, before the time */
  .bsub .lim { flex: none; font-size: 11.5px; color: var(--warn-text, var(--warn)); white-space: nowrap; }
  /* a worker's copy and how far along its plan is: whole, before the time */
  .bsub .cpm { flex: none; display: inline-grid; place-items: center; color: var(--fg-3); }
  .bsub .pl { flex: none; font-size: 11.5px; color: var(--fg-2); white-space: nowrap; }
  /* a worker's second line, what it does: a row of its own under its name, the whole width; the worker's words — one line, an ellipsis, a
     word without spaces too; what waits for the owner in the colour of a warning */
  .bsub.two-line { flex-wrap: wrap; row-gap: 0; }
  .wdoes { flex: 1 0 100%; min-width: 0; padding-left: 48px; font-size: 11.5px; line-height: 1.35; color: var(--fg-3); white-space: nowrap; overflow: hidden; text-overflow: ellipsis; overflow-wrap: normal; }
  .wdoes.ask { color: var(--warn-text, var(--warn)); }
  /* words for a screen reader only */
  .vh { position: absolute; width: 1px; height: 1px; overflow: hidden; clip-path: inset(50%); white-space: nowrap; }
  /* ---- the bot's conversations: one line each — a long title, one word without spaces too, ends with an ellipsis and the
     state after it stays whole; the workers a conversation started stand under it, a step deeper */
  .crow { position: relative; display: flex; align-items: center; min-width: 0; border-radius: var(--r-1); }
  .crow:hover { background: var(--bg-3); }
  .crow.on { background: var(--accent-soft); }
  .crow > .bsub { flex: 1 1 auto; width: auto; min-width: 0; }
  .crow > .bsub, .crow > .bsub:hover, .crow > .bsub.on { background: transparent; }
  .bsub.conv .t { display: block; white-space: nowrap; text-overflow: ellipsis; overflow-wrap: normal; }
  .stw { flex: none; font-size: 11.5px; color: var(--fg-3); white-space: nowrap; }
  .stw.waiting, .stw.waiting_budget, .stw.waiting_limit, .stw.waiting_host_limit, .stw.waiting_day { color: var(--warn-text, var(--warn)); } .stw.working { color: var(--fg-1); } .stw.missing { color: var(--bad); }
  /* a conversation the owner's pause or the wait of its settings holds — the colour of what waits for an event */
  .stw.paused, .stw.waiting_settings { color: var(--info-text, var(--info)); }
  /* what waits for an event — a conversation a wait will wake, a task that waits — is one colour, here and on "Work"; not the
     one of what waits for the owner */
  .stw.waiting_wake, .irow .stw.waiting { color: var(--info-text, var(--info)); }
  /* "close" at the line: shown under the pointer and on focus; a finger closes from the menu of the conversation's head */
  /* (in the place of the state, on a plate of its own: every line kept 26 px for a cross that the tasks and the common chat never have, and a name was
     "Upda…") */
  .th-close { position: absolute; top: 0; bottom: 0; right: 0; height: auto; width: 34px; padding: 0 5px 0 0; justify-content: flex-end; color: var(--fg-3); opacity: 0; pointer-events: none; border-radius: 0 var(--r-1) var(--r-1) 0; background: linear-gradient(90deg, transparent, var(--bg-3) 10px); }
  .crow.on .th-close { background: linear-gradient(90deg, transparent, var(--accent-soft) 10px), linear-gradient(90deg, transparent, var(--bg-1) 10px); }
  .crow:hover .th-close, .th-close:focus-visible { opacity: 1; pointer-events: auto; }
  .th-close:hover { color: var(--fg-1); }
  .crow:hover:has(.th-close) .stw, .crow:has(.th-close:focus-visible) .stw { visibility: hidden; }   /* (the state gives its place to it whole, not half a word) */
  @media (hover: none) { .th-close { display: none; } }
  .bsub.deep { padding-left: 44px; }
  .sess-more.deep { margin-left: 32px; width: calc(100% - 42px); }
  /* a task under its conversation: one line as a conversation's — the title cut, the state whole, in the states' column */
  .irow { display: flex; align-items: center; min-width: 0; border-radius: var(--r-1); }
  .irow:hover { background: var(--bg-3); }
  .irow.on { background: var(--accent-soft); }
  .irow > .bsub { flex: 1 1 auto; width: auto; min-width: 0; }
  .irow > .bsub, .irow > .bsub:hover { background: transparent; }
  .bsub.item .t { display: block; white-space: nowrap; text-overflow: ellipsis; overflow-wrap: normal; }
  .stw.needs_owner { color: var(--warn-text, var(--warn)); }
  /* the workers linked to a task, a step under it */
  .bsub.deeper { padding-left: 64px; }
  .sess-more.deeper { margin-left: 52px; width: calc(100% - 62px); }
  /* the tasks were not read: the service's words and the time of the list shown, under the conversations */
  .it-warn { margin: 2px 2px 4px 24px; padding: 5px 8px; border-radius: var(--r-1); background: var(--warn-soft); color: var(--fg-1); font-size: 12px; line-height: 1.4; overflow-wrap: anywhere; }
  .bsub.add { color: var(--fg-3); }
  .bsub.add:hover:not(:disabled) { color: var(--fg-1); }
  .orph { padding: 6px 8px 2px 24px; font-size: 11px; font-weight: 600; letter-spacing: .04em; text-transform: uppercase; color: var(--fg-3); overflow-wrap: anywhere; }
  /* what the service refused, in its words, right under what it is about */
  .th-err { display: flex; align-items: flex-start; gap: 6px; margin: 0 2px 4px 24px; padding: 5px 4px 5px 8px; border-radius: var(--r-1); background: var(--bad-soft); color: var(--fg-1); font-size: 12px; line-height: 1.4; }
  .th-err > span { flex: 1 1 auto; min-width: 0; overflow-wrap: anywhere; padding-top: 3px; }
  .th-err > button { flex: none; color: var(--fg-3); }
  .th-note { flex: none; margin-bottom: 8px; }
  .th-note > button { flex: none; }
  /* a conversation is being opened: one quiet line over the one that is open */
  .th-wait { flex: none; display: flex; align-items: center; gap: 8px; min-width: 0; margin-bottom: 8px; padding: 2px 4px; font-size: 12.5px; color: var(--fg-3); }
  .th-wait > span:last-child { min-width: 0; overflow-wrap: anywhere; }
  /* ---- the page "New bot": the head with its title; the form scrolls its cards itself, its line of buttons under them */
  .bot-new-head h1 { margin: 0; font-size: 15px; font-weight: 650; min-width: 0; overflow-wrap: anywhere; }
  .bot-new-body { display: flex; flex-direction: column; padding: 0; overflow: hidden; --form-bg: var(--bg-1); }
  /* "＋" while a new bot's draft is there: a dot of the accent (the words in its name) */
  .new-bot { position: relative; }
  .new-bot .unsaved { position: absolute; top: 5px; right: 5px; width: 7px; height: 7px; border-radius: 50%; background: var(--accent); box-shadow: 0 0 0 2px var(--bg-1); }
  /* ---- the empty state */
  .bot-empty { display: grid; place-items: center; align-content: center; text-align: center; gap: 8px; padding: 32px 16px; color: var(--fg-3); }
  .bot-empty.big { padding: 56px 20px; }
  .bot-empty .ic { width: 44px; height: 44px; border-radius: 14px; background: var(--bg-3); display: grid; place-items: center; color: var(--fg-2); margin-bottom: 4px; }
  .bot-empty b { color: var(--fg-1); font-size: 15px; }
  .bot-empty .et { max-width: 460px; line-height: 1.5; overflow-wrap: anywhere; }
  .bot-empty .create { margin-top: 8px; }
  .bot-wait { height: 100%; align-content: center; }
  .bot-wait .et { max-width: 460px; overflow-wrap: anywhere; line-height: 1.5; }
  .spin { width: 14px; height: 14px; border-radius: 50%; border: 2px solid currentColor; border-right-color: transparent; animation: bspin .8s linear infinite; display: inline-block; }
  @keyframes bspin { to { transform: rotate(360deg); } }
  /* ---- the bot's head over its conversation */
  .bot-head { gap: 10px; --ring: var(--bg-1); }
  @media (pointer: coarse) { .bot-head > :global(.bot-ava) { --ava: 34px !important; } }   /* (the bar is 44 px there) */
  .bh { display: flex; flex-direction: column; min-width: 0; line-height: 1.25; }
  .bh .bn { font-size: 15px; font-weight: 650; }
  .bn-sub { font-weight: 500; color: var(--fg-2); }
  .bsub-line { font-size: 12px; color: var(--fg-3); }
  /* one line each in the bar: a long name ends with an ellipsis, whole in the tooltip and in the list */
  .bh .bn, .bsub-line { min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .bsub-line .warn { color: var(--warn-text, var(--warn)); }
  .head-chip { flex: none; }
  .bots-content { display: flex; flex-direction: column; }
  .bots-content > .thread { flex: 1; height: auto; min-height: 0; }
  .bots-content > :global(.bot-empty), .bots-content > .empty { flex: 1; }
  /* ---- the main area and the panels beside the conversation share the width (the conversation from 620 px, a panel from its basis;
     the panels take the spare width first, up to their most, then the conversation; below the sum of the bases both give way
     together). The stage is the main area's place in the frame: its width is the rule's */
  .bots-stage { grid-column: 3; grid-row: 1; display: flex; min-width: 0; min-height: 0; overflow: hidden; }
  .bots-stage > .bots-main { flex: 1 1 620px; }
  /* from a window of 2000 px the conversation's basis is 720 px; the rule of the panels (botViews.ts `dockedFor`) keeps counting 620 */
  @media (min-width: 2000px) { .bots-stage > .bots-main { flex-basis: 720px; } }
  @media (max-width: 859px) { .bots-stage { grid-column: 2; } }
  @media (max-width: 599px) { .bots-stage { grid-column: 1; } }
  .bot-dock { flex: calc(var(--grow, 1) * 1000) 1 var(--basis, 360px); max-width: var(--max, none); min-width: 0; min-height: 0; display: flex; flex-direction: column; border-left: 1px solid var(--line-1); background: var(--bg-1); outline: 2px solid transparent; outline-offset: -2px; transition: outline-color .2s ease; }
  /* a view asked for that stands here: a frame of the accent for a second (with no transition when the system asks for less motion) */
  .bot-dock[data-lit] { outline-color: var(--accent); }
  @media (prefers-reduced-motion: reduce) { .bot-dock { transition: none; } }
  .dock-head { flex: none; display: flex; align-items: center; gap: 2px; height: var(--top-h); padding: 0 8px 0 16px; border-bottom: 1px solid var(--line-1); }
  .dock-head h2 { flex: 0 1 auto; min-width: 0; margin: 0; font-size: 11.5px; font-weight: 600; letter-spacing: .06em; text-transform: uppercase; color: var(--fg-3); overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .dock-head .sp { flex: 1; }
  /* "The bot’s settings" with what is not saved yet */
  .dock-head .unsaved { display: inline-block; width: 7px; height: 7px; margin-left: 7px; border-radius: 50%; background: var(--accent); vertical-align: middle; }
  .dock-head button { flex: none; color: var(--fg-3); }
  .dock-body { flex: 1; min-height: 0; min-width: 0; display: flex; flex-direction: column; }
  .dock-body > :global(*) { flex: 1; min-height: 0; min-width: 0; }
  /* a view of the bot in the main area, over the conversation: the main area's own padding is its edge (the form of "Settings" keeps its
     cards and its line of buttons in a column of 880 px itself) */
  .bot-view { flex: 1; min-height: 0; min-width: 0; display: flex; flex-direction: column; }
  .bot-view:not([data-bot-pane="settings"]) :global(.side-body) { padding: 4px 2px 16px; }
  /* the views of a conversation with no pane to stand in: the same row and the same place as SessionPane's */
  .vpane { flex: 1; min-height: 0; min-width: 0; display: flex; flex-direction: column; }
  .vrow { flex: none; display: flex; align-items: center; gap: 3px; padding: 0 0 3px; margin-bottom: 4px; border-bottom: 1px solid var(--line-1); container: views / inline-size; }
  .vrow .sp { flex: 1; }
  /* "Read again" of a view at the row's end: the size of SessionPane's buttons of the row (its `.tabs > button`), so the row keeps its
     height whichever view is selected */
  @media (max-width: 599px), (pointer: coarse) {
    .vtool { position: relative; z-index: 1; min-width: 44px; height: 32px; min-height: 32px !important; }
    .vtool::after { content: ''; position: absolute; inset: -5px 0 -7px; }
    .vrow { padding-bottom: 0; margin-bottom: 1px; gap: 2px; }
  }
  .vstack { position: relative; flex: 1; min-height: 0; min-width: 0; display: flex; flex-direction: column; }
  .vconv { flex: 1; min-height: 0; min-width: 0; display: flex; flex-direction: column; }
  .vconv.off { visibility: hidden; }
  .vconv > .empty { flex: 1; }
  .vover { position: absolute; inset: 0; display: flex; flex-direction: column; min-height: 0; min-width: 0; }
  /* a narrow conversation column: the chips live in the composer, the head keeps the name and the state */
  @media (max-width: 1279px) { .head-chip { display: none; } }
  /* ---- a phone: the list is one screen, the conversation the next */
  .bots-top { gap: 8px; }
  /* the switch in the top bar of "Jobs" and "Roles" on a phone: the first row, as wide as it can be */
  @media (max-width: 599px) { :global(.rt-top.in-bots) > .bots-seg { display: flex; flex: 1 1 auto; } :global(.rt-top.in-bots) > .bots-seg button { flex: 1 1 0; min-width: 0; padding: 0 8px; } :global(.rt-top.in-bots) > .bots-seg.four { min-width: 0; } :global(.rt-top.in-bots) > .bots-seg.four button { flex: 1 1 auto; padding: 0 4px; gap: 3px; } }
  .bots-top .bots-seg { flex: 1; display: flex; }
  .bots-phone-list { display: flex; flex-direction: column; gap: 8px; padding: 8px 10px 12px; }
  @media (max-width: 599px) {
    .bot-head { gap: 6px; padding: 0 4px 0 2px; }
    .bot-head .bh .bn { font-size: 14px; }
    .bots-content { padding: 4px 6px 6px; }
    .bline { min-height: 56px; padding: 10px; }
    .bsub { min-height: 44px; padding: 9px 10px 9px 30px; font-size: 14px; }
    .bsub .t.mono { font-size: 13px; }
    /* a phone: no line of the list wraps — a worker's title is cut as a conversation's is, what stands after it stays whole */
    .bsub .t { display: block; white-space: nowrap; text-overflow: ellipsis; overflow-wrap: normal; }
    .bsub.deep { padding-left: 50px; }
    .sess-more.deep { margin-left: 38px; width: calc(100% - 48px); }
    .bsub.deeper { padding-left: 70px; }
    .sess-more.deeper { margin-left: 58px; width: calc(100% - 68px); }
    .it-warn { margin-left: 30px; font-size: 13px; }
    .stw, .bsub .lim, .bsub .pl { font-size: 13px; }
    .orph { padding-left: 30px; }
    .th-err { margin-left: 30px; font-size: 13px; }
    .gh { font-size: 14px; }
  }
</style>
