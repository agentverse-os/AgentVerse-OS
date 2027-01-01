// State of the "Agents" app: data (workplaces, inbox, models — from the cloudos-agents service), UI state (section,
// Code/Thread view, selection, canvas, panels) and actions on sessions (through the core API via the service proxy). The
// canvas layout is stored in the core (kv agents.layout) — shared across all devices; the rest lives in the browser.
import { untrack } from 'svelte';
import { api, agents, byProvider, familyRank, plainId, socketRefused, type GateModel, type Workspaces, type WsProject, type SessionInfo, type SessionUsage, type PtyInfo, type Inbox, type Models, type Account, type AgentDef, type Skill, type Routine, type Run, type ChatStatus, type SimpleChat, type ChatRoutes, type Engine, type BrowserPrefs, type Limit, type Bot, type InboxItem, type LongCard } from './api';
import { clearChatCache } from './chatCache';
import { forgetting } from './ownerData';
import { threadsOf, liveIds, openIds, roomChats, threadState, workerHome, THREAD_GRACE, type ThreadState } from './botThreads';
import { ledgerOf, limitsOf, type LedgerRow, type Limits } from './botRequests';
import { itemsApi, NO_ITEMS, readAsks, type Items, type Item, type AskEntry } from './botItems';
import { familyWindow, retiredOf, RETIRED_ENGINES } from './adapters';
import { bounded } from './bounds';
import { unpricedOf } from './botWorkers';
import { botCtx, type PanelContext } from './botContext';
import { workersSig, workersProgress, statesOf, atWorkOf, adapterMs, type WorkerProgress } from './botProgress';
import { adapterOf, keepsTalk } from './botAdapter';
import { copiesRemoved, listed, copiesLook, copyKnown, copyView, type CopyAt, type CopyView, type CopyKnown, type CopySaid, type Listed, type Worktrees, type CopiesKept } from './botCopies';
import { pauseOf, pauseWords, workersDiary, limitUntil, type Pause, type WorkerSaid } from './botPause';
import { listOf, wakeOf, undeliveredOf, countsOf, countsWords, type InboxList, type InboxEntry, type InboxCounts, type Wake, type UndeliveredCard } from './botInbox';
import { spendOf, exhausted, type Spend } from './botLimits';
import { isPane, PINNED_DEFAULT, type BotPane } from './botViews';
import { offeredSets, type FaceSet } from './bots';
import { readFlowCards, readPlace, type FlowCard, type Place } from './flowsLite';
import { readRoomCards, readRoom, roomOfChat, type RoomCard } from './roomsLite';
import { FILES } from './uploads';
export { retiredOf } from './adapters';
import { toast } from './toast.svelte';
import { notify } from './notify.svelte';
import type { MenuItem } from './menu.svelte';
import { t, tn, fmt, locale } from './i18n';
import type { EngineAsk } from './BotEngineAsk.svelte';
import { asleep, cutOff, phaseOf, DOT, canvasBy, type CanvasBy } from './canvasBoards';
import { fold } from './fold.svelte';

export type Section = 'work' | 'inbox' | 'chat' | 'routines' | 'models' | 'settings';
export type Ref = { project: string; kind: 'pty' | 'session'; id: string };
/** Canvas card: `w` columns (1–3) × `h` rows of 100 px (2–12; 4 ≈ the previous 440 px) */
export type Card = Ref & { w: number; h: number };
export const ROW_UNIT = 100, GRID_GAP = 14, H_DEF = 4, H_MIN = 2, H_MAX = 12, W_MAX = 3;
/** The grid of the canvas itself has rows of 6 px with no gap between them (app.css, "canvas and cards"); what stands on it leaves the
 *  14 px under itself as a margin. A card of `h` rows takes `fineRows(h)` of them — 19 a row: 114 px, the row of 100 and its gap, so
 *  its height and its place are what they were —, a collapsed card or anything else as many as its own height needs (`fineRowsFor`):
 *  collapsed cards stand a gap apart, not a row of 100 px each. */
export const ROW_FINE = 6;
export const fineRows = (h: number) => Math.round(h * (ROW_UNIT + GRID_GAP) / ROW_FINE);
export const fineRowsFor = (px: number) => Math.max(1, Math.ceil((px + GRID_GAP) / ROW_FINE));
/** Old layouts stored the height as 1 | 2 (rows of 440 px) — convert to rows of 100 px */
export function normCard(c: Card): Card { const h = c.h <= 2 ? c.h * 4 : c.h; return { ...c, w: Math.min(W_MAX, Math.max(1, Math.round(c.w || 1))), h: Math.min(H_MAX, Math.max(H_MIN, Math.round(h || H_DEF))) }; }
// names are getters: recomputed on a language change (reactive t()) The section `routines` is the section of bots now: the id stays,
// so a stored or linked `routines` opens it; its present screens are two of its three places ("Jobs", "Roles"). (`tab` — the word of
// the phone's bar where the name of the section does not stand in one line there: app.css `--tabbar-h`)
export const SECTIONS: { id: Section; icon: string; readonly name: string; readonly tab?: string }[] = [
  { id: 'work', icon: 'grid', get name() { return t('sec.work'); }, get tab() { return t('sec.workTab'); } }, { id: 'inbox', icon: 'inbox', get name() { return t('sec.inbox'); } }, { id: 'chat', icon: 'chat', get name() { return t('sec.chat'); } },
  { id: 'routines', icon: 'bot', get name() { return t('sec.bots'); } }, { id: 'models', icon: 'layers', get name() { return t('sec.models'); } }, { id: 'settings', icon: 'settings', get name() { return t('sec.settings'); } },
];
/** The place inside the section of bots: the bots themselves, the tasks (routines and runs), the roles (templates and
 *  skills), the workflows */
export type BotsTab = 'bots' | 'tasks' | 'roles' | 'flows';
/** A bot's live state, derived from the sessions of its workspace that carry its tag. */
export type BotStatus = { kind: 'waiting' | 'working' | 'quiet' | 'stopped'; waiting: number; working: number; since: number;
  /** with `stopped`: the workspace is starting */
  starting?: boolean;
  /** the owner's pause of the bot, by its record — only while the service names `bot_pause` */
  paused?: Pause | null;
  /** "queued N · not delivered M" of the host's inbox — only while the service has it and the bot's records were read */
  inbox?: InboxCounts | null;
  /** the core's spending stop of the bot's running workspace, by the service's verdict in its record — a stop only */
  spend?: Spend | null };
/** A conversation of a bot as its list shows it: the common chat (`id` null — not opened yet) or one open next to it; its
 *  session in the tree (null — the tree does not have it), its state in one word (botThreads.ts), when it was opened
 *  (Unix seconds; 0 for the common chat) and the workers it started, newest first. */
export type BotConv = { id: string | null; common: boolean; session: SessionInfo | null; state: ThreadState; created_at: number; workers: SessionInfo[] };
export const key = (r: Ref) => `${r.project}:${r.id}`;
export const TREE_LIMIT = 8;
/** How long a start asked from here stands while the tree does not say the workspace runs or failed (ms) */
export const START_LIMIT = 180_000;
/** What asks to read a bot's ledger of the requests within this time is one read (ms) — the hub's frames of one request come one after the
 *  other: the decision and the deed, `bot_jobs` and `bot_request` of a job */
const LEDGER_GATHER_MS = 300;
export const activity = (s: SessionInfo) => s.updated_at || s.created_at;
export const same = (a: Ref, b: Ref) => a.project === b.project && a.id === b.id;
export const msg = (e: unknown) => (e instanceof Error ? e.message : String(e));
/** Who else hears the hub (the bots' jobs, jobsState.svelte.ts): every frame as it came, and `{kind: 'hub_open'}` when a socket came up again — what
 *  the hub sent while there was none is lost (a service of `bot_request_events` marks the snapshot it sends in place of the frames an app fell
 *  behind on — `workspaces` with `lagged: true`; the calls read back what both missed, botCalls.svelte.ts) */
export const hubTaps = new Set<(m: Record<string, unknown>) => void>();
export const phone = () => typeof matchMedia === 'function' && matchMedia('(max-width: 599px)').matches;
/** Touch device without hover: Enter in the composer inserts a line break, sending is by button */
/** Reset the UI cache: all CacheStorage (including Desktop's cloudos-shell service worker) and a reload bypassing the cache */
export async function hardReload() {
  try { await clearChatCache(); } catch {}   // conversation cache on the device
  try { localStorage.removeItem('agents.ws'); } catch {}   // tree snapshot for opening offline
  // (what the owner has chosen and not sent, and what is on its way to a room, is no part of the interface, uploads.ts)
  try { if ('caches' in window) { for (const k of await caches.keys()) if (k !== FILES) await caches.delete(k); } } catch {}
  try { if ('serviceWorker' in navigator) { for (const r of await navigator.serviceWorker.getRegistrations()) await r.update(); } } catch {}
  const u = new URL(location.href); u.searchParams.set('r', String(Date.now())); location.replace(u.toString());
}
export const touch = () => typeof matchMedia === 'function' && matchMedia('(hover: none) and (pointer: coarse)').matches;
const narrow = () => typeof matchMedia === 'function' && matchMedia('(max-width: 1099px)').matches;
const ls = (k: string) => { try { return localStorage.getItem(k); } catch { return null; } };
/** what the main area of a bot shows: its conversation, or one of its views */
export type BotMain = 'chat' | 'work' | 'memory' | 'settings';
/** the views pinned beside the conversation, as the device keeps them (`agents.botPanes`): none kept — "Work" and "Memory" */
function readPinned(): BotPane[] {
  try { const v = JSON.parse(ls('agents.botPanes') ?? 'null'); if (Array.isArray(v)) return v.filter(isPane).filter((x, i, a) => a.indexOf(x) === i); } catch {}
  return [...PINNED_DEFAULT];
}
/** the width the owner gave each panel (`agents.botPaneW`): whole pixels from 300 to 4000 */
function readPaneW(): Partial<Record<BotPane, number>> {
  const out: Partial<Record<BotPane, number>> = {};
  try { const v = JSON.parse(ls('agents.botPaneW') ?? '{}'); if (v && typeof v === 'object' && !Array.isArray(v)) for (const [k, w] of Object.entries(v)) if (isPane(k) && typeof w === 'number' && Number.isFinite(w) && w >= 300 && w <= 4000) out[k] = Math.round(w); } catch {}
  return out;
}

// ---------- what a workspace reports ---------- A workspace is not trusted: its ids go into request paths and into the
// tree, so an entry whose id is not plain (api.ts `plainId`) is dropped where it enters the store — a project, a
// conversation, a terminal, a queued message, a background task, an "Inbox" card. A conversation with nothing to drop
// stays the same object.
const plainList = <T>(list: unknown, id: (x: T) => unknown): T[] => (Array.isArray(list) ? (list as T[]).filter(x => plainId(id(x))) : []);
function cleanSession(s: SessionInfo): SessionInfo {
  const bad = (s.tasks ?? []).some(x => !plainId(x?.task_id)) || (s.queued ?? []).some(x => !plainId(x?.id));
  return bad ? { ...s, tasks: s.tasks && plainList(s.tasks, (x: NonNullable<SessionInfo['tasks']>[number]) => x?.task_id), queued: s.queued && plainList(s.queued, (x: NonNullable<SessionInfo['queued']>[number]) => x?.id) } : s;
}
export const cleanSessions = (list: unknown): SessionInfo[] => plainList(list, (s: SessionInfo) => s?.id).map(cleanSession);
const cleanPtys = (list: unknown): PtyInfo[] => plainList(list, (p: PtyInfo) => p?.id);
const cleanProjects = (list: unknown): WsProject[] => plainList(list, (p: WsProject) => p?.name).map(p => ({ ...p, sessions: cleanSessions(p.sessions), ptys: cleanPtys(p.ptys) }));
const cleanWs = (ws: Workspaces): Workspaces => ({ ...ws, projects: cleanProjects(ws.projects) });
export const cleanChat = (c: ChatStatus): ChatStatus => ({ ...c, sessions: cleanSessions(c.sessions) });
function cleanInbox(i: Inbox): Inbox {
  const items = <T extends { project: string; session: SessionInfo }>(l: unknown): T[] => plainList(l, (x: T) => (plainId(x?.project) ? x?.session?.id : null)).map(x => ({ ...x, session: cleanSession(x.session) }));
  return { ...i, waiting: items<InboxItem>(i.waiting), failed: items<InboxItem>(i.failed), done: items<InboxItem>(i.done), long: i.long && items<LongCard>(i.long),
    memory: i.memory && plainList(i.memory, (c: NonNullable<Inbox['memory']>[number]) => c?.project).map(c => (c.session == null || plainId(c.session) ? c : { ...c, session: null })),
    // the bots' questions: read as the copies of the tasks are (botItems.ts); a service from before them sends none
    asks: readAsks(i.asks),
    // the steps of the workflows that wait for the owner or fell
    flows: readFlowCards(i.flows),
    // the rooms of the bots that stand until the owner presses or writes
    rooms: readRoomCards(i.rooms) };
}
/** A card or a selection read back from the device or from the core's layout: only with a plain project and id */
const plainRef = (r: unknown): boolean => !!r && plainId((r as Ref).project) && plainId((r as Ref).id);

// ---------- data ----------
class Data {
  ws = $state<Workspaces | null>(null);
  inbox = $state<Inbox | null>(null);
  models = $state<Models | null>(null);
  accounts = $state<Account[]>([]);
  projectAccounts = $state<Record<string, string>>({});
  /** Accounts blocked by a limit hit: id → RFC3339 */
  accountsBlocked = $state<Record<string, string>>({});
  /** The account a conversation gets when it names none, as the core picks it: engine → project → account id. Only for the
   *  engines that take one by themselves (Antigravity); no entry — the project gate. */
  accountsAuto = $state<Record<string, Record<string, string>>>({});
  /** The proxy's catalog (GET /gate/models) by workspace ('' — every gate the core knows) for the forms that have no
   *  conversation to ask: the card of an agent and of a bot, the default models. Read on first need, again after a minute. */
  gateCatalog = $state<Record<string, GateModel[]>>({});
  private gateCatalogAt: Record<string, number> = {};
  async loadGateCatalog(workspace = '') {
    if (Date.now() - (this.gateCatalogAt[workspace] ?? 0) < 60000) return;
    this.gateCatalogAt[workspace] = Date.now();
    try { const r = await api.gateModels(workspace || undefined); this.gateCatalog[workspace] = r.targets.flatMap(tg => tg.models); } catch { this.gateCatalogAt[workspace] = 0; }
  }
  error = $state('');
  /** `features` — what the service knows beyond the one of before (`thread_budget` — the budget of a bot's
   *  conversations; the form shows its field only then): a service of before has none */
  health = $state<{ ok: boolean; cloudd: boolean; version: string; cloudd_version?: string | null; hub_subscriptions?: number; hub_derived?: { inbox: boolean; chat: boolean }; features?: string[] } | null>(null);
  loading = $state(false);
  wsLoading = $state(false);
  wsError = $state('');
  /** The tree is shown from the last snapshot on the device (no connection): the snapshot timestamp; 0
   *  — live */
  wsOffline = $state(0);
  private wsSaveT: ReturnType<typeof setTimeout> | null = null;
  /** The last tree snapshot — in localStorage (≈75 KB) so the installed app opens offline: conversations are then drawn from the feed cache */
  private persistWs() {
    if (this.wsSaveT) clearTimeout(this.wsSaveT);
    if (forgetting()) return;
    this.wsSaveT = setTimeout(() => { this.wsSaveT = null; try { if (this.ws && !forgetting()) localStorage.setItem('agents.ws', JSON.stringify({ at: Date.now(), ws: $state.snapshot(this.ws) })); } catch {} }, 2000);
  }
  private restoreWs(): boolean {
    try {
      const raw = localStorage.getItem('agents.ws'); if (!raw) return false;
      const c = JSON.parse(raw) as { at: number; ws: Workspaces }; if (!c?.ws?.projects) return false;
      this.ws = cleanWs(c.ws); this.wsOffline = c.at || Date.now(); return true;
    } catch { return false; }
  }
  inboxLoading = $state(false);
  inboxError = $state('');
  modelsLoading = $state(false);
  modelsError = $state('');
  modelsToday = $state<Models | null>(null);
  modelsTodayError = $state('');
  accountsLoading = $state(false);
  accountsError = $state('');
  chatLoading = $state(false);
  chatError = $state('');
  chatsError = $state('');
  chatsLoaded = $state(false);
  routinesLoading = $state(false);
  routinesError = $state('');
  /** the lists of the roles and the tasks that never came — not answered yet, or failed: nothing is known of them, so none of them is "none yet" */
  routinesUnread = $state<Record<string, boolean>>({ agents: true, routines: true, runs: true, skills: true });
  /** one of the lists was refused now, and each of them came before: what stands is the last of it. The settings refused alone leave the lists fresh */
  routinesOld = $state(false);
  private inboxSeq = 0;
  private modelsSeq = 0;
  private accountsSeq = 0;
  private chatSeq = 0;
  private routinesSeq = 0;
  /** Number of the last tree request: the answer to an earlier request (a periodic poll started before the session was created)
   *  does not overwrite
   * a fresher one — otherwise a new session flickered in the tree until the
   * next poll */
  /** Event hub: the tree and statuses arrive by push; while the hub is alive, polling
   *  /workspaces is not needed */
  hubLive = $state(false);
  /** Derived values have already arrived over the hub (otherwise the section
   *  loads them itself once) */
  hubInbox = $state(false);
  hubChat = $state(false);
  private hubSock: WebSocket | null = null;
  private hubWait = 2;
  private hubTimer: ReturnType<typeof setTimeout> | null = null;
  private hubLast = 0;
  /** when the hub's socket of now came (ms): what was read before it may have missed a signal */
  private hubOpenAt = 0;
  private hubWatch: ReturnType<typeof setInterval> | null = null;
  private netWatched = false;
  /** The network came back or the app left the background: do not wait for the reconnect pause, bring the hub up right away;
   * if the socket counts as alive — check it with a ping: no frame within 5 s (half-open after a network change) — close and bring
   * up anew */
  kickHub() {
    if (typeof WebSocket === 'undefined') return;
    const sock = this.hubSock;
    if (sock) {
      if (sock.readyState !== WebSocket.OPEN) return;
      // open, but there was never a snapshot (frames got lost) — do not check, bring up
      // anew
      if (!this.hubLive) { this.hubWait = 2; try { sock.close(); } catch {} return; }
      const before = this.hubLast; try { sock.send('{"kind":"ping"}'); } catch {}
      setTimeout(() => { if (this.hubSock === sock && this.hubLast === before) { this.hubWait = 2; try { sock.close(); } catch {} } }, 5000);
      return;
    }
    if (this.hubTimer) { clearTimeout(this.hubTimer); this.hubTimer = null; }
    this.hubWait = 2; this.connectHub();
  }
  private watchNetwork() {
    if (this.netWatched || typeof window === 'undefined') return; this.netWatched = true;
    window.addEventListener('online', () => this.kickHub());
    document.addEventListener('visibilitychange', () => { if (document.visibilityState === 'visible') this.kickHub(); });
  }
  connectHub() {
    if (this.hubSock || typeof WebSocket === 'undefined') return;
    this.watchNetwork();
    const url = `${location.origin.replace(/^http/, 'ws')}/agents/api/hub`;
    let sock: WebSocket;
    try { sock = new WebSocket(url); } catch { return; }
    this.hubSock = sock; this.hubLast = Date.now();
    // (the panel login: a socket back after one that was open, refused before it opened — the app asks why over HTTP)
    let opened = false;
    // silence watchdog: the service sends a frame or a ping at least every 25 s; a minute without frames means a half-open socket (a network change on the
    // phone), close and reconnect
    if (this.hubWatch) clearInterval(this.hubWatch);
    this.hubWatch = setInterval(() => { if (this.hubSock === sock && Date.now() - this.hubLast > 60000) { try { sock.close(); } catch {} } }, 10000);
    // (a socket back: what the hub said meanwhile is lost — the ledgers of the bots' requests shown are read again, as the jobs are by the hook)
    sock.onopen = () => { opened = true; this.hubWait = 2; this.hubLast = Date.now(); this.hubOpenAt = Date.now(); if (this.hubOpened) { this.wsChanged(null); this.ledgersChanged(); for (const f of hubTaps) { try { f({ kind: 'hub_open' }); } catch {} } } this.hubOpened = true; };
    sock.onmessage = (ev) => {
      this.hubLast = Date.now();
      let m: any; try { m = JSON.parse(String(ev.data)); } catch { return; }
      if (m && typeof m === 'object') for (const f of hubTaps) { try { f(m); } catch {} }
      // A snapshot of the whole tree is what the hub greets a socket with, what it sends a client that fell behind instead of the
      // frames it could not take (agents hub.rs `client`, `Lagged`), and what it sends everyone every half a minute — and the
      // three look alike. After the first two the hub's signals are lost: what was sent while the socket was not there, what was
      // skipped. The `bots` signal is not sent twice, so the records of the bots — the tree and "Inbox" are read against them —
      // are read anew with every snapshot …and so are the copies of the bots' items the app holds: their signal (`bot_items`) is
      // not sent twice either …and so are the records of the inboxes of the bots shown now (`bot_inbox` is not sent twice either)
      // — not more often than once a minute each, and at once after the socket came (`inboxBySnapshot`)
      if (m.kind === 'workspaces') { this.ws = { projects: cleanProjects(m.projects), today: m.today ?? this.ws?.today ?? { cost_usd: 0, turns: 0 } } as Workspaces; this.wsError = ''; this.error = ''; this.wsOffline = 0; if (!this.hubLive) this.hubLive = true; this.botsChanged(); this.refreshBotItems(); this.inboxBySnapshot(); this.settleStarts(); ui.prune(); this.persistWs(); for (const p of m.projects ?? []) this.noteEnginesV(p.name, p.engines_v); this.noteWsStates();
        // (the snapshot in place of the frames this app fell behind on — the frames of the requests were lost too: the ledgers shown are read again, as
        // when the socket comes back; botCalls.svelte.ts reads back the calls)
        if (m.lagged === true && this.requestEvents()) this.ledgersChanged(); }
      else if (m.kind === 'project' && this.ws) {
        const p = this.ws.projects.find(x => x.name === m.name);
        if (p) { p.sessions = cleanSessions(m.sessions); p.ptys = cleanPtys(m.ptys); p.reachable = m.reachable ?? p.reachable; this.ws = { ...this.ws, projects: [...this.ws.projects] }; this.settleStarts(); ui.prune(); this.noteEnginesV(m.name, m.engines_v); this.noteWsStates(); }
        else this.loadWs();
      }
      // the service derives "Inbox" and the "Chat" status from the same snapshot and sends them on change; polling —
      // only without the hub
      else if (m.kind === 'inbox') { this.inbox = cleanInbox({ waiting: m.waiting ?? [], failed: m.failed ?? [], done: m.done ?? [], memory: m.memory ?? [], long: m.long ?? [], asks: m.asks ?? [], undelivered: m.undelivered ?? [], server: m.server ?? [], flows: m.flows ?? [], rooms: m.rooms ?? [], today: m.today ?? this.inbox?.today ?? { cost_usd: 0, turns: 0 } } as Inbox); this.settleAsks(Date.now()); this.settleFlows(Date.now()); this.settleRooms(Date.now()); this.settleUndelivered(Date.now()); this.inboxError = ''; this.inboxLoading = false; this.hubInbox = true; this.syncBadge(); }
      else if (m.kind === 'chat') { const { kind: _k, ...st } = m; this.chat = cleanChat(st as ChatStatus); this.chatError = ''; this.hubChat = true; }
      else if (m.kind === 'chats') { if (ui.section === 'chat') this.loadChats(); }
      else if (m.kind === 'limits') { this.limits = (m.limits ?? []) as Limit[]; }
      // notification channels: a channel or a binding changed — here, on another device, or a "once" binding went away by
      // itself
      else if (m.kind === 'notify') { void notify.load(); }
      // the records of the bots changed — a bot was made, edited or removed, a conversation of one was opened or closed,
      // its common chat was made or started anew —, here or on another device: read in whatever section is open, for the
      // tree of workspaces, "Inbox" and a bot's state all go by the record (which conversations are the bot's own)
      else if (m.kind === 'bots') { this.botsChanged(); this.ledgersChanged(); }
      // the service's copy of a bot's items changed (their list, a field of one, the words of a read that failed): read
      // again — if the app holds that bot's copy at all
      else if (m.kind === 'bot_items') { if (plainId(m.bot)) this.botItemsChanged(m.bot); }
      // the records of a bot's inbox changed (a new one, another state, one removed) — read again, if the app holds them; the wake
      // of a workspace changed — its project in the tree takes it at once
      else if (m.kind === 'bot_inbox') { if (plainId(m.bot)) this.botInboxChanged(m.bot); }
      // the bot's jobs or their runs changed — its ledger of the requests is read again while it is shown
      else if (m.kind === 'bot_jobs') { if (plainId(m.bot)) this.requestsChanged(m.bot); }
      // a row of a bot's ledger of the requests appeared or changed — its ledger is read again while it is shown, none of a bot not shown (the
      // lines of the requests in the feeds read nothing then; botCalls.svelte.ts hears the calls in the same frame) …and the ledger shown of
      // another bot of its workspace that says the limits: the workspace's counters are its bots' together
      else if (m.kind === 'bot_request') { if (plainId(m.bot) && this.requestEvents()) this.requestsOfWorkspace(m.bot); }
      else if (m.kind === 'workspace_wake') { if (plainId(m.workspace)) this.putWake(m.workspace, m.wake); }
      // where the workers of a bot stand, as its adapter read it — sent when it changed while they work
      else if (m.kind === 'bot_progress') { if (plainId(m.bot)) this.progressFrame(m.bot, m.workers_progress, m.at); }
    };
    const down = () => {
      if (this.hubSock !== sock) return;
      this.hubSock = null; this.hubLive = false; this.hubInbox = false; this.hubChat = false;
      if (!opened && this.hubOpened) socketRefused();
      if (this.hubWatch) { clearInterval(this.hubWatch); this.hubWatch = null; }
      const w = this.hubWait; this.hubWait = Math.min(30, w * 2);
      if (this.hubTimer) clearTimeout(this.hubTimer);
      this.hubTimer = setTimeout(() => { this.hubTimer = null; this.connectHub(); }, w * 1000);
    };
    sock.onclose = down; sock.onerror = () => { try { sock.close(); } catch {} };
  }
  private wsSeq = 0;
  async loadWs() {
    const n = ++this.wsSeq; const began = Date.now(); this.wsLoading = true;
    try { const ws = await agents.workspaces(); if (n !== this.wsSeq) return; this.ws = cleanWs(ws); this.wsError = ''; this.error = ''; this.wsOffline = 0; this.settleStarts(); this.persistWs(); this.watchThreads(began); this.noteWsStates(); }
    catch (e) { if (n === this.wsSeq) { this.wsError = msg(e); this.error = this.wsError; if (!this.ws) this.restoreWs(); } }
    finally { if (n === this.wsSeq) this.wsLoading = false; }
  }
  async loadInbox() {
    const seq = ++this.inboxSeq; this.inboxLoading = true; const began = Date.now();
    try { const value = await agents.inbox(); if (seq !== this.inboxSeq) return false; this.inbox = cleanInbox(value); this.settleAsks(began); this.settleFlows(began); this.settleRooms(began); this.settleUndelivered(began); this.inboxError = ''; this.syncBadge(); return true; }
    catch (e) { if (seq === this.inboxSeq) this.inboxError = msg(e); return false; }
    finally { if (seq === this.inboxSeq) this.inboxLoading = false; }
  }
  /** Model context window from the price catalog (Settings → Routes, "window"), otherwise by family; null — unknown */
  contextOf(model: string | null | undefined): number | null {
    if (!model) return null;
    const base = model.replace(/\[1m\]$/, '').replace(/:batch$/, '');
    const row = this.models?.models.find(m => m.id === base);
    const c = row?.price?.context; if (typeof c === 'number' && c > 0) return c;
    return familyWindow(model);
  }
  async loadModels(days = 1) {
    const seq = ++this.modelsSeq; this.modelsLoading = true;
    const period = agents.models(days);
    const [report, today] = await Promise.allSettled([period, days === 1 ? period : agents.models(1)]);
    if (seq !== this.modelsSeq) return false;
    if (report.status === 'fulfilled') { this.models = report.value; this.modelsError = ''; } else this.modelsError = msg(report.reason);
    if (today.status === 'fulfilled') { this.modelsToday = today.value; this.modelsTodayError = ''; } else this.modelsTodayError = msg(today.reason);
    this.modelsLoading = false; return report.status === 'fulfilled' && today.status === 'fulfilled';
  }
  async loadAccounts() {
    const seq = ++this.accountsSeq; this.accountsLoading = true;
    try { const a = await api.accounts(); if (seq !== this.accountsSeq) return false; this.accounts = a.accounts; this.projectAccounts = a.defaults; this.accountsBlocked = a.blocked ?? {}; this.accountsAuto = a.auto ?? {}; this.accountsError = ''; return true; }
    catch (e) { if (seq === this.accountsSeq) this.accountsError = msg(e); return false; }
    finally { if (seq === this.accountsSeq) this.accountsLoading = false; }
  }
  /** Browser in the session: per-workspace settings from the service; off until the owner enables it */
  browser = $state<Record<string, BrowserPrefs>>({});
  browserLoaded = false;
  async loadBrowser(force = false) { if (this.browserLoaded && !force) return; try { const s = await agents.settings(); this.browser = s.browser ?? {}; this.browserLoaded = true; } catch {} }
  browserOf(project: string): BrowserPrefs { return this.browser[project] ?? {}; }
  /** Spending limits: the numbers from the service settings, the usage — from the hub snapshot (cost_today per workspace, today
   *  in total) */
  limits = $state<Limit[]>([]);
  async loadLimits() { try { const s = await agents.settings(); this.limits = (s.limits ?? []) as Limit[]; } catch {} }
  /** The tightest of the project's limits (its own and the total) from 80 %; `blocked` — the action is "stop" and the
   *  usage ≥ the limit */
  budgetOf(project: string): { scope: string; per_day: number; action: string; spent: number; pct: number; blocked: boolean } | null {
    const lims = this.limits.filter(l => l.per_day > 0 && (l.scope === 'total' || l.scope === project));
    if (!lims.length) return null;
    const p = this.project(project);
    let worst: { scope: string; per_day: number; action: string; spent: number; pct: number; blocked: boolean } | null = null;
    for (const l of lims) {
      const spent = l.scope === 'total' ? (this.ws?.today?.cost_usd ?? 0) : (p?.cost_today ?? 0);
      const pct = spent / l.per_day * 100; const cand = { scope: l.scope, per_day: l.per_day, action: l.action, spent, pct, blocked: l.action === 'stop' && spent >= l.per_day };
      if (!worst || cand.blocked && !worst.blocked || cand.blocked === worst.blocked && pct > worst.pct) worst = cand;
    }
    return worst && worst.pct >= 80 ? worst : null;
  }
  async setBrowser(project: string, patch: BrowserPrefs) {
    const next = { ...this.browser, [project]: { ...(this.browser[project] ?? {}), ...patch } };
    await agents.saveSettings({ browser: next } as any); this.browser = next;
  }
  /** What was shared from the phone (share_target): waits for the composer of the open
   *  conversation */
  pendingShare = $state<{ text: string; files: { name: string; type: string; data: string; size: number }[] } | null>(null);
  /** Badge on the app icon: the number of pending requests from "Inbox", of the bots' questions, of the steps of workflows that wait or fell and of the rooms that stand; 0 — clear */
  private badgeN = -1;
  syncBadge() {
    const n = (this.inbox?.waiting ?? []).reduce((a, w) => a + Math.max(1, (w.pending ?? []).length), 0) + this.asksOpen.length + this.flowsOpen.length + this.roomsOpen.length + this.budgetHeld.length + this.undelivered.length;
    if (n === this.badgeN) return; this.badgeN = n;
    try { const nav = navigator as Navigator & { setAppBadge?: (n: number) => Promise<void>; clearAppBadge?: () => Promise<void> }; if (n > 0) void nav.setAppBadge?.(n); else void nav.clearAppBadge?.(); } catch {}
  }
  /** Persistent storage: so the browser does not purge the conversation cache and the tree snapshot; the answer is
   *  remembered for "About" */
  storagePersisted = $state<boolean | null>(null);
  async persistStorage() {
    try { const st = navigator.storage; if (!st?.persist) return; this.storagePersisted = (await st.persisted()) || (await st.persist()); } catch {}
  }
  /** Deferred beforeinstallprompt event (Chrome): the "Install app" button in Settings → About */
  installPrompt = $state<(Event & { prompt: () => Promise<void> }) | null>(null);
  installed = $state(typeof matchMedia === 'function' && matchMedia('(display-mode: standalone)').matches);
  /** Hash of the main script of the current UI build (assets/index-XXXX.js) */
  uiBuild(): string { const m = Array.from(document.scripts).map(s => s.src.match(/assets\/index-([\w-]+)\.js/)?.[1]).find(Boolean); return m ?? ''; }
  /** The UI on the server is newer than the open one: index.html is read bypassing the cache and the main
   *  script hash is compared */
  uiStale = $state(false);
  uiServerBuild = $state('');
  async checkUiFresh() {
    try {
      const base = (document.querySelector('base')?.getAttribute('href') ?? '/agents/').replace(/[^/]*$/, '');
      const r = await fetch(`${base}index.html?fresh=${Date.now()}`, { cache: 'no-store' }); if (!r.ok) return;
      const srv = (await r.text()).match(/assets\/index-([\w-]+)\.js/)?.[1] ?? '';
      const mine = this.uiBuild(); this.uiServerBuild = srv;
      if (srv && mine && srv !== mine) this.uiStale = true;
    } catch {}
  }
  /** The service's health, read at the start and every 30 s. A read that fails says the service is not reached and keeps what
   *  the last good one named of what it knows (`features`): one read lost while the service restarts or a phone changes its
   *  network does not make the service one of before */
  async loadHealth() { try { this.health = await agents.health(); } catch { const f = this.health?.features; this.health = { ok: false, cloudd: false, version: '', ...(f !== undefined ? { features: f } : {}) }; } }
  // scratch chat and agents/routines/runs (the
  // service)
  chat = $state<ChatStatus | null>(null);
  chats = $state<SimpleChat[]>([]);
  /** Engines per workspace (agentd engines.rs): what is installed; loaded when the "+" menu opens and cached for 5 minutes */
  engines = $state<Record<string, Engine[]>>({});
  private enginesAt: Record<string, number> = {};
  /** when a read of a workspace's catalog failed last (ms): it is not asked again within a minute, however often a panel or a
   *  frame of the hub asks */
  private enginesFailed: Record<string, number> = {};
  /** a read of a workspace's catalog on its way: asked again meanwhile, it is the same read */
  private enginesGoing: Record<string, Promise<Engine[]>> = {};
  /** Engine catalog version from the hub (the install stamp in the workspace): when it changes the catalog is
   *  re-read, the "+" menu and
   * the engine list refresh without a reload, in any tab and on the phone (the install may have run from another window) */
  private enginesV: Record<string, number> = {};
  noteEnginesV(project: string, v: unknown) {
    if (typeof v !== 'number') return;
    const prev = this.enginesV[project]; this.enginesV[project] = v;
    if (prev !== undefined && prev !== v) { this.enginesAt[project] = 0; if (this.engines[project]) void this.loadEngines(project, true); this.wsChanged(project); }
  }
  // ---- a workspace changed: it was started or stopped, reached again, its engines installed anew (`engines_v`), or the hub came
  // back — counted by workspace (`wsStamp`): what an agent once said it does not have is asked again after such a change (where a
  // bot's workers stand)
  private wsWas: Record<string, string> = {};
  private wsEpoch: Record<string, number> = {};
  private hubEpoch = 0;
  private hubOpened = false;
  private noteWsStates() {
    for (const p of untrack(() => this.ws?.projects ?? [])) {
      const now = `${p.status}|${p.reachable}`; const was = this.wsWas[p.name];
      if (was !== now) { this.wsWas[p.name] = now; if (was !== undefined) this.wsChanged(p.name); }
    }
  }
  /** A workspace changed (null — the hub came back: any of them may have): an agent shown that answered without the field is
   *  asked again */
  private wsChanged(project: string | null) {
    if (project) this.wsEpoch[project] = (this.wsEpoch[project] ?? 0) + 1; else this.hubEpoch++;
    for (const id of Object.keys(this.progressWant)) if (untrack(() => this.progress[id]?.list === null)) this.progressCheck(id);
  }
  private wsStamp(project: string | null | undefined): string { return `${this.hubEpoch}:${project ? this.wsEpoch[project] ?? 0 : 0}`; }
  async loadEngines(project: string, force = false, refresh = false): Promise<Engine[]> {
    if (!force && this.engines[project] && Date.now() - (this.enginesAt[project] ?? 0) < 300000) return this.engines[project];
    if (!force && Date.now() - (this.enginesFailed[project] ?? 0) < ENGINES_RETRY_MS) return this.engines[project] ?? [];
    const going = this.enginesGoing[project]; if (going && !force) return going;
    let read: Promise<Engine[]> | null = null;
    read = (async () => {
      try { const r = await api.engines(project, refresh); this.engines[project] = r.engines; this.enginesAt[project] = Date.now(); delete this.enginesFailed[project]; return r.engines; }
      catch { this.enginesFailed[project] = Date.now(); return this.engines[project] ?? []; }
      finally { if (this.enginesGoing[project] === read) delete this.enginesGoing[project]; }
    })();
    this.enginesGoing[project] = read;
    return read;
  }
  chatRoutes = $state<ChatRoutes | null>(null);
  chatRoutesLoading = $state(false);
  chatRoutesError = $state('');
  async loadChatRoutes() {
    if (this.chatRoutesLoading) return; this.chatRoutesLoading = true;
    try { this.chatRoutes = await agents.chatRoutes(); this.chatRoutesError = ''; }
    catch (e) { this.chatRoutesError = msg(e); }
    finally { this.chatRoutesLoading = false; }
  }
  agentsList = $state<AgentDef[]>([]);
  routines = $state<Routine[]>([]);
  runs = $state<Run[]>([]);
  skills = $state<Skill[]>([]);
  mailPaused = $state(false);
  /** The zone the routine schedules run in (settings.timezone; null — the server's own) and its offset from UTC in minutes.
   *  `offsets` — the same clock as far ahead as a schedule is looked (`[from unix, minutes ahead of UTC]`, an entry per
   *  change of the clocks), for the module of shared logic; `skew` — the server's clock minus this device's, seconds: the
   *  scheduler fires by the server's. */
  routinesZone = $state<{ name: string | null; offset: number; offsets: [number, number][]; skew: number }>({ name: null, offset: 0, offsets: [[0, 0]], skew: 0 });
  zoneAsked = false;
  /** Only the simple chat list (the hub's `chats` signal) */
  private chatsSeq = 0;
  async loadChats() {
    const seq = ++this.chatsSeq;
    try { const r = await agents.chats(); if (seq !== this.chatsSeq) return false; this.chats = r.chats; this.chatsLoaded = true; this.chatsError = ''; return true; }
    catch (e) { if (seq === this.chatsSeq) this.chatsError = msg(e); return false; }
  }
  async loadChat() {
    const seq = ++this.chatSeq; this.chatLoading = true;
    const [scratch, simple] = await Promise.allSettled([agents.chat(), agents.chats()]);
    if (seq !== this.chatSeq) return false;
    if (scratch.status === 'fulfilled') { this.chat = cleanChat(scratch.value); this.chatError = ''; } else this.chatError = msg(scratch.reason);
    if (simple.status === 'fulfilled') { this.chats = simple.value.chats; this.chatsLoaded = true; this.chatsError = ''; } else this.chatsError = msg(simple.reason);
    this.chatLoading = false; return scratch.status === 'fulfilled' && simple.status === 'fulfilled';
  }
  async loadRoutines() {
    const seq = ++this.routinesSeq; this.routinesLoading = true;
    const [a, r, x, sk, st] = await Promise.allSettled([agents.agentsList(), agents.routines(), agents.runs({ limit: 100 }), agents.skills(), agents.settings()]);
    if (seq !== this.routinesSeq) return false;
    if (a.status === 'fulfilled') this.agentsList = a.value.agents;
    if (r.status === 'fulfilled') {
      this.routines = r.value.routines; this.routinesZone = { name: r.value.timezone ?? null, offset: r.value.utc_offset_min ?? 0, offsets: r.value.utc_offsets?.length ? r.value.utc_offsets : [[0, r.value.utc_offset_min ?? 0]], skew: r.value.now ? r.value.now - Date.now() / 1000 : 0 };
      // The schedules run on the owner's clock: the first browser to open the section names the zone, but only while that
      // changes nothing — with a schedule already working on the server clock the owner switches by hand (the hint under
      // the schedule field). An automated browser is not the owner and never sets the zone.
      const scheduled = r.value.routines.some(x => x.enabled && x.trigger?.kind === 'schedule');
      if (!r.value.timezone && !this.zoneAsked && !scheduled && !navigator.webdriver) { this.zoneAsked = true; const zone = Intl.DateTimeFormat().resolvedOptions().timeZone; if (zone) agents.saveSettings({ timezone: zone }).then(() => this.loadRoutines()).catch(() => {}); }
    }
    if (x.status === 'fulfilled') this.runs = x.value.runs;
    if (sk.status === 'fulfilled') this.skills = sk.value.skills;
    if (st.status === 'fulfilled') this.mailPaused = !!st.value.mail_paused;
    const lists = Object.entries({ agents: a, routines: r, runs: x, skills: sk });
    for (const [k, v] of lists) if (v.status === 'fulfilled') this.routinesUnread[k] = false;
    this.routinesOld = lists.some(([, v]) => v.status === 'rejected') && !Object.values(this.routinesUnread).some(Boolean);
    this.routinesError = [a, r, x, sk, st].filter(v => v.status === 'rejected').map(v => msg((v as PromiseRejectedResult).reason)).join(' · ');
    this.routinesLoading = false; return !this.routinesError;
  }
  /** All core projects, including service ones (scratch): for finding a session by link and for
   *  "Inbox". */
  get allProjects(): WsProject[] { return this.ws?.projects ?? []; }
  /** The owner's projects — without service ones (`hidden`): the "Workplaces" tree, the create menu,
   *  settings. */
  get projects(): WsProject[] { return this.allProjects.filter(p => !p.hidden); }
  get running(): WsProject[] { return this.projects.filter(p => p.status === 'running'); }
  /** Running ones together with the service scratch (the "Chat" section): for account
   *  defaults. */
  get runningAll(): WsProject[] { return this.allProjects.filter(p => p.status === 'running'); }
  project(name: string) { return this.allProjects.find(p => p.name === name); }
  sessions(): (SessionInfo & { ws: string })[] { return this.allProjects.flatMap(p => p.sessions.map(s => ({ ...s, ws: p.name }))); }
  infoOf(r: Ref | null): SessionInfo | PtyInfo | null {
    if (!r) return null; const p = this.project(r.project); if (!p) return null;
    return r.kind === 'pty' ? p.ptys.find(x => x.id === r.id) ?? null : p.sessions.find(x => x.id === r.id) ?? null;
  }
  refOf(s: SessionInfo & { ws: string }): Ref { return { project: s.ws, kind: 'session', id: s.id }; }
  get waiting() { return this.sessions().filter(s => s.status === 'waiting'); }
  // ---- the bots' questions to the owner: "Inbox" bring them (`asks`), whatever section is open — the hub greets a socket
  // with "Inbox" and sends them anew when a question is asked, answered or replaced. The copies of the bots' tasks are not
  // read for them.
  /** The keys of the questions answered from here, with when (ms): gone at once from "Inbox", the badge and a bot's state
   *  — and they do not come back with a frame of "Inbox" put together before the answer. A key is forgotten once "Inbox"
   *  put together after the answer do not carry it (`settleAsks`): a question that comes back with the same id (the answer
   *  did not reach the bot) is shown again */
  asksDone = $state<Record<string, number>>({});
  /** The bots' questions that wait for the owner, those that waited longest first */
  get asksOpen(): AskEntry[] { const done = this.asksDone; return (this.inbox?.asks ?? []).filter(a => !done[a.key]); }
  /** The badge of "Inbox": the conversations that wait for a decision, the bots' questions, the steps of workflows that wait or fell , the rooms that stand (a bot
   * who waits in one is among the conversations) and the bots' conversations whose budget holds their events */
  get waitingCount(): number { return this.waiting.length + this.asksOpen.length + this.flowsOpen.length + this.roomsOpen.length + this.budgetHeld.length + this.undelivered.length; }
  /** The living conversations of the bots whose budget of a conversation is used up (`waits_for: "budget"` of their records
   *  in the tree): the bot's events in their queues wait for the owner's message. A former chat or a closed conversation is
   *  not the bot's any more — nothing of it waits for the owner. */
  get budgetHeld(): { bot: Bot; session: SessionInfo }[] {
    return this.bots.flatMap(b => { const live = liveIds(b); return this.botSessions(b).filter(s => live.has(s.id) && s.waits_for === 'budget').map(s => ({ bot: b, session: s })); });
  }
  askAnswered(key: string) {
    // "Inbox" carried it once and do not now: the service has dropped it already (its frame came before the answer did) —
    // nothing to hide. A question the app knows from a read of its task only is hidden: a frame put together before the
    // answer may still bring it
    if (this.asksDone[key] || (this.askKeysSeen.has(key) && !(this.inbox?.asks ?? []).some(a => a.key === key))) return;
    this.asksDone = { ...this.asksDone, [key]: Date.now() }; this.syncBadge();
  }
  /** the keys of the questions "Inbox" have carried since the app started */
  private askKeysSeen = new Set<string>();
  /** "Inbox" came — a frame of the hub when it came, or a reading by when it began (`from`, ms): the answered keys they do
   *  not carry, if they were put together after the answer, are forgotten */
  private settleAsks(from: number) {
    const keys = new Set((this.inbox?.asks ?? []).map(a => a.key));
    for (const k of keys) this.askKeysSeen.add(k);
    const gone = Object.entries(this.asksDone).filter(([k, at]) => from >= at && !keys.has(k)).map(([k]) => k);
    if (gone.length) this.asksDone = Object.fromEntries(Object.entries(this.asksDone).filter(([k]) => !gone.includes(k)));
  }
  // ---- the steps of the workflows that wait for the owner or fell: the group `flows` of "Inbox", the same four as of the questions
  // above. A key is new for every question (`<flow>:<run>:<step>:<since>`), so an answered one never comes back as another
  /** The keys answered from here, with when (ms): the card goes at once and does not come back with a frame put together before the answer */
  flowsDone = $state<Record<string, number>>({});
  private flowKeysSeen = new Set<string>();
  /** Those that wait for the owner, the longest first — the number on "Inbox", on the tab "Workflows" and on the icon of the app count them */
  get flowsOpen(): FlowCard[] { const done = this.flowsDone; return ((this.inbox?.flows ?? []) as FlowCard[]).filter(c => !done[c.key]); }
  flowAnswered(key: string) {
    if (this.flowsDone[key] || (this.flowKeysSeen.has(key) && !((this.inbox?.flows ?? []) as FlowCard[]).some(c => c.key === key))) return;
    this.flowsDone = { ...this.flowsDone, [key]: Date.now() }; this.syncBadge();
  }
  private settleFlows(from: number) {
    const keys = new Set(((this.inbox?.flows ?? []) as FlowCard[]).map(c => c.key));
    for (const k of keys) this.flowKeysSeen.add(k);
    const gone = Object.entries(this.flowsDone).filter(([k, at]) => from >= at && !keys.has(k)).map(([k]) => k);
    if (gone.length) this.flowsDone = Object.fromEntries(Object.entries(this.flowsDone).filter(([k]) => !gone.includes(k)));
  }
  // ---- the rooms of the bots that stand — eight asks made, the money of the day spent, a workspace that stopped in the middle: the group `rooms` of "Inbox", the
  // same four. A key is new for every time a room comes to stand; a bot who waits for the owner's leave is in `waiting`, like any chat, and is not repeated here
  /** The keys answered from here, with when (ms): the card goes at once and does not come back with a frame put together before the press */
  roomsDone = $state<Record<string, number>>({});
  private roomKeysSeen = new Set<string>();
  /** The rooms that stand until the owner presses "Continue" or writes, the longest first — the number on "Inbox", on the icon of the app and "waiting for you N" of
  the list of bots count them */
  get roomsOpen(): RoomCard[] { const done = this.roomsDone; return ((this.inbox?.rooms ?? []) as RoomCard[]).filter(c => !done[c.key]); }
  roomAnswered(key: string) {
    if (this.roomsDone[key] || (this.roomKeysSeen.has(key) && !((this.inbox?.rooms ?? []) as RoomCard[]).some(c => c.key === key))) return;
    this.roomsDone = { ...this.roomsDone, [key]: Date.now() }; this.syncBadge();
  }
  private settleRooms(from: number) {
    const keys = new Set(((this.inbox?.rooms ?? []) as RoomCard[]).map(c => c.key));
    for (const k of keys) this.roomKeysSeen.add(k);
    const gone = Object.entries(this.roomsDone).filter(([k, at]) => from >= at && !keys.has(k)).map(([k]) => k);
    if (gone.length) this.roomsDone = Object.fromEntries(Object.entries(this.roomsDone).filter(([k]) => !gone.includes(k)));
  }
  /** Whose place in a room a chat is: the room's id; '' — of a room that is gone, or it is not known of which; null — an ordinary chat. The hub's record says it,
   *  else the records of the bots do: the tree has no chat of a workspace that does not run. Never what the core has answered: that has `origin` alone */
  roomOf(project: string, id: string): string | null {
    const s = this.project(project)?.sessions.find(x => x.id === id); const said = roomOfChat(s);
    if (said || s?.room != null) return said;
    for (const b of this.bots) if (b.workspace === project) { const r = roomChats(b).get(id); if (r !== undefined) return r; }
    return said;
  }
  /** The workspaces started from here (a bot's question waits for one of them): when the start was asked (ms). The core may
   *  answer while the workspace is still starting, so a start stands until the tree says it runs or it failed — or for
   *  `START_LIMIT` at most */
  starting = $state<Record<string, number>>({});
  /** A workspace is starting: started from here and the tree says neither that it runs nor that it failed, or the tree says
   *  it is starting (`starting`, `pending` — the core's words, cloudd coder.rs) */
  startingOf(ws: string): boolean {
    const st = this.project(ws)?.status;
    return st === 'starting' || st === 'pending' || (!!this.starting[ws] && st !== 'running' && st !== 'failed');
  }
  /** The tree came: a start it says has ended (the workspace runs, or failed) is over — a later stop is a stop, not a start */
  private settleStarts() {
    const done = Object.keys(this.starting).filter(ws => { const st = this.project(ws)?.status; return st === 'running' || st === 'failed'; });
    if (done.length) this.starting = Object.fromEntries(Object.entries(this.starting).filter(([ws]) => !done.includes(ws)));
  }

  // ---- workspace bots: the records from the service; their live state comes from the session tree the hub keeps fresh
  bots = $state<Bot[]>([]);
  botsLoaded = $state(false);
  botsLoading = $state(false);
  botsError = $state('');
  /** The service has no bots yet (an older one answers 404): the section shows its empty state and nothing else */
  botsMissing = $state(false);
  private botsSeq = 0;
  private botsAt = 0;
  /** The number of the latest reading of the list begun, and of the reading the list comes from: what a page was answered
   *  by the service in between (a bot's common chat) is newer than the list until a later reading has come */
  get botsAsked(): number { return this.botsSeq; }
  botsRead = $state(0);
  /** the records changed while a reading of them was on its way: one more follows it */
  private botsAgain = false;
  /** `workspace:session` of the conversations with a bot's chat tag the tree had when the reading the list comes from began */
  private botsChats = new Set<string>();
  private chatsInTree(): Set<string> { return new Set(this.allProjects.flatMap(p => p.sessions.filter(s => s.bot?.kind === 'chat').map(s => `${p.name}:${s.id}`))); }
  async loadBots() {
    const seq = ++this.botsSeq; this.botsLoading = true; this.botsAt = Date.now(); this.botsAgain = false;
    // (the tree is looked at, not followed: an effect that calls this must not come to run at every change of the tree)
    const chats = untrack(() => this.chatsInTree());
    try { const r = await agents.bots(); if (seq !== this.botsSeq) return false; this.bots = r?.bots ?? []; this.botsRead = seq; this.botsChats = chats; this.botsError = ''; this.botsMissing = false; this.botsLoaded = true; ui.resolveWant(); return true; }
    catch (e) {
      if (seq !== this.botsSeq) return false;
      if ((e as { status?: number }).status === 404) { this.bots = []; this.botsRead = seq; this.botsMissing = true; this.botsError = ''; this.botsLoaded = true; }
      else this.botsError = msg(e);
      return false;
    }
    finally { if (seq === this.botsSeq) { this.botsLoading = false; if (this.botsAgain) void this.loadBots(); } }
  }
  /** The records of the bots changed: the hub said so (its `bots` signal — no more than a reason to read), or may not
   *  have been heard (a snapshot of the tree: the socket has just come up, or fell behind). The list is read now. A
   *  reading already on its way may have been answered before the change, and whoever waits for it is owed its answer:
   *  it is left to end, and one more reading follows it — two signals in a row are two readings one after the other,
   *  never two at once, and the last state is the one that stays. */
  botsChanged() { if (this.botsLoading) this.botsAgain = true; else void this.loadBots(); }
  /** by bot: the pair of times (`updated_at` of the record here, `now.settings_at` of its context) the list was read again for */
  private botsBehindFor: Record<string, string> = {};
  /** The adapter's settings file carries a record of bot `id` newer than the one here (`seen` past `upd`): this device's record is behind —
   *  the list is read again, once for such a pair of times, whatever reads of the context follow */
  botBehind(id: string, upd: number, seen: number) { const k = `${upd}:${seen}`; if (this.botsBehindFor[id] === k) return; this.botsBehindFor[id] = k; this.botsChanged(); }
  /** The tree has something the records do not account for: the list is read again, not more often than every half a
   *  minute. A session with the tag of a bot the app has not heard of (made on another device). And — should the hub's
   *  signal about the records be lost, or the hub not be there and the tree be polled — a session with the chat tag of a
   *  bot the app knows, in that bot's workspace, that its record does not name and that came into the tree after the
   *  reading the list comes from began: a conversation opened on another device, not a former chat (that one was there
   *  before, and is asked about once). */
  maybeReloadBots() {
    if (this.botsMissing || this.botsLoading || Date.now() - this.botsAt < 30000) return;
    const known = new Map(this.bots.map(b => [b.id, { workspace: b.workspace, live: liveIds(b) }]));
    const news = (project: string, s: SessionInfo) => {
      if (!s.bot?.id) return false;
      const b = known.get(s.bot.id); if (!b) return true;
      return s.bot.kind === 'chat' && b.workspace === project && !b.live.has(s.id) && !this.botsChats.has(`${project}:${s.id}`);
    };
    if (this.allProjects.some(p => p.sessions.some(s => news(p.name, s)))) void this.loadBots();
  }
  bot(id: string | null | undefined): Bot | null { return id ? this.bots.find(b => b.id === id) ?? null : null; }
  /** The bot a session belongs to — only one the app knows; a deleted bot leaves its sessions ordinary */
  botOf(s: SessionInfo | null | undefined): Bot | null { return s?.bot?.id ? this.bot(s.bot.id) : null; }
  /** The sessions of the bot's workspace that carry its tag */
  botSessions(b: Bot): SessionInfo[] { return (this.project(b.workspace)?.sessions ?? []).filter(s => s.bot?.id === b.id); }
  /** The bot's current common chat: the one its record names, while agentd lists it (an older chat left by "start the
   * chat anew" is an ordinary conversation of the workspace) */
  botChatOf(b: Bot): SessionInfo | null { return b.chat_session ? this.botSessions(b).find(s => s.id === b.chat_session && s.bot?.kind === 'chat') ?? null : null; }
  /** The bot's workers, newest first */
  botWorkers(b: Bot): SessionInfo[] { return this.botSessions(b).filter(s => s.bot?.kind === 'worker').sort((x, y) => activity(y) - activity(x)); }
  // ---- a conversation a bot's record names and the tree does not have. Whether it is lost is told by this device's own
  // clock and its own reading of the tree — not by the service's clock against the device's (the two differ), and not by a
  // frame of the hub (one may have been put together before the conversation was made, and come after it). The
  // conversation is "opened a moment ago" for `THREAD_GRACE` from the moment the app first saw it so; then the app reads
  // the tree itself (with a live hub nothing else would), and it is lost when a reading begun after the grace comes back
  // without it too. Even then all that is known is that the workspace's list does not have the session: the list is cut
  // when it is too long (agents hub.rs `SESSIONS_MAX`, `LISTS_MAX`), so the section says that much and no more.
  /** `workspace:session` → when (this device's clock, ms) it was first seen named by a record and absent from the tree */
  private unseen = new Map<string, number>();
  /** …those of them that a reading of the tree begun after their grace did not have either */
  lostThreads = $state<ReadonlySet<string>>(new Set());
  private unseenTimer: ReturnType<typeof setTimeout> | null = null;
  private unseenAsked = 0;
  /** The records against the tree: called when either changes, when a grace ends and — with `began`, the moment the
   *  reading was asked for — when a reading of the tree by this app has come. Nothing is told of a workspace that is
   *  stopped or not reached, nor from a tree kept on the device: there the count starts anew. */
  watchThreads(began = 0) {
    const now = Date.now(); const grace = THREAD_GRACE * 1000; const still = new Set<string>(); const lost = new Set<string>(); let due = false; let next = Infinity;
    for (const b of this.bots) {
      const open = threadsOf(b); const p = open.length ? this.project(b.workspace) : undefined;
      if (!p || p.status !== 'running' || p.reachable === false || this.wsOffline) continue;
      const chats = new Set(this.botSessions(b).filter(s => s.bot?.kind === 'chat').map(s => s.id));
      for (const t of open) {
        if (chats.has(t.session)) continue;
        const k = `${b.workspace}:${t.session}`; const since = this.unseen.get(k) ?? now; still.add(k); this.unseen.set(k, since);
        if (this.lostThreads.has(k) || (began && began - since >= grace)) lost.add(k);
        else if (now - since >= grace) due = true;
        else next = Math.min(next, since + grace);
      }
    }
    for (const k of [...this.unseen.keys()]) if (!still.has(k)) this.unseen.delete(k);
    if (lost.size !== this.lostThreads.size || [...lost].some(k => !this.lostThreads.has(k))) this.lostThreads = lost;
    // a grace is over: the tree is read, once; a reading that failed is asked for again after as long
    if (due) { if (now - this.unseenAsked >= grace) { this.unseenAsked = now; void this.loadWs(); } next = Math.min(next, this.unseenAsked + grace); }
    if (this.unseenTimer) clearTimeout(this.unseenTimer);
    this.unseenTimer = next === Infinity ? null : setTimeout(() => { this.unseenTimer = null; this.watchThreads(); }, Math.max(0, next - now) + 50);
  }
  /** What stands under a bot: its conversations — the common chat first, then the ones the owner opened next to it, in that
   *  order —, each with its state and the workers it started; and `orphans` — the workers no living conversation started (a
   *  conversation closed since, a former chat). A conversation of the record the tree does not have is `missing` only when
   *  that can be told (`watchThreads`): the workspace runs and is reached, the tree is not a snapshot kept on the device, and
   *  a reading of the tree begun after the conversation's grace did not have it either; until then it is `unknown`. The common
   *  chat is never `missing`: the section makes sure of it when it is shown. (The bot's places in the rooms are no rows here,
   *  and the workers they started stand among the orphans.) */
  botTree(b: Bot): { convs: BotConv[]; orphans: SessionInfo[] } {
    const lost = this.lostThreads;
    const p = this.project(b.workspace); const chats = this.botSessions(b).filter(s => s.bot?.kind === 'chat');
    const told = !!p && p.status === 'running' && p.reachable !== false && !this.wsOffline;
    const live = openIds(b); const workers = this.botWorkers(b);
    const conv = (id: string | null, common: boolean, created_at: number): BotConv => {
      const s = id ? chats.find(x => x.id === id) ?? null : null;
      const state: ThreadState = s ? threadState(s) : !common && told && !!id && lost.has(`${b.workspace}:${id}`) ? 'missing' : 'unknown';
      return { id, common, session: s, state, created_at, workers: id ? workers.filter(w => workerHome(w, live) === id) : [] };
    };
    return { convs: [conv(b.chat_session, true, 0), ...threadsOf(b).map(t => conv(t.session, false, t.created_at))], orphans: workers.filter(w => !workerHome(w, live)) };
  }
  /** The conversation the bot's panel is about while `sub` is open in its section (`ui.botSub`): a conversation open next
   *  to the common chat — itself; a worker — the one that started it; anything else — the common chat (null) */
  botPanelThread(b: Bot, sub: string): string | null {
    if (sub === 'chat') return null;
    const open = threadsOf(b);
    if (open.some(t => t.session === sub)) return sub;
    const by = this.botWorkers(b).find(w => w.id === sub)?.bot?.by;
    return by && open.some(t => t.session === by) ? by : null;
  }
  botStatus(b: Bot): BotStatus {
    // the bot's own: its living conversations and its workers. A former chat or a closed conversation still carries the
    // bot's tag, but it is an ordinary conversation of the workspace now and does not speak for the bot
    const p = this.project(b.workspace); const live = liveIds(b); const list = this.botSessions(b).filter(s => s.bot?.kind === 'worker' || live.has(s.id));
    // …and its questions to the owner, as "Inbox" have them: a stopped workspace's too — the question waits all the same
    const asks = this.asksOpen.filter(a => a.bot === b.id).length;
    // …and its conversations whose budget holds the bot's events for the owner's word, and those at the end of the chain of
    // continuations after the limit: they wait for the owner's word or another sign-in, as a budget does
    const waiting = list.filter(s => s.status === 'waiting' || (live.has(s.id) && (s.waits_for === 'budget' || (s.waits_for === 'limit' && limitUntil(s) == null)))).length + asks;
    const working = list.filter(s => s.alive && (s.status === 'working' || s.status === 'starting')).length;
    const since = list.reduce((m, s) => Math.max(m, activity(s)), 0) || b.updated_at || b.created_at;
    // (the owner's pause, by the record: only while the service names it — a service from before has no such field)
    const rec = this.knows('bot_pause') ? pauseOf(b) : null;
    // (what waits in the host's inbox and what did not go: only with a service that has it and once it was read)
    const inbox = this.hasInbox() ? this.botInbox[b.id]?.counts ?? null : null;
    // (the core's spending stop, by the service's verdict: of a workspace that does not run only with a service that looks at it there
    // too — `spendSaid`)
    const sp = spendOf(b);
    if (!p || p.status !== 'running') return { kind: 'stopped', waiting: asks, working: 0, since, starting: this.startingOf(b.workspace), paused: rec, inbox, spend: sp?.stop && this.spendSaid(false) ? sp : null };
    // (the workspace runs an older agent — its context said no `now.paused`: the pause does not hold there)
    const paused = rec && this.pauseUnheld[b.id] === this.wsStamp(b.workspace) ? { ...rec, holds: false } : rec;
    return { kind: waiting ? 'waiting' : working ? 'working' : 'quiet', waiting, working, since, paused, inbox, spend: sp?.stop ? sp : null };
  }
  // ---- a bot's items (in the code an item, the owner reads "task", botItems.ts): the service's copy of each bot's, read for
  // the bots the owner looks at — again at their hub's signal `bot_items`, with every snapshot of the tree (the signal is not
  // sent twice), and every ten seconds of the section of bots while there is no hub. The copy answers for a stopped workspace
  // too.
  /** The copies the app holds, by bot; a bot without an entry has not been read yet */
  botItems = $state<Record<string, Items>>({});
  /** the bots whose copy was asked for: they are read again at their signal */
  private itemsAsked = new Set<string>();
  private itemsBusy = new Set<string>();
  private itemsAgain = new Set<string>();
  /** The bot whose list of items was started anew under the owner's eyes (its epoch changed while a card was open, or a
   *  close or an answer went to the new list): the panel says so until the owner puts the words away or opens another card.
   *  `did` — what the owner's write did in the new list: closed its item `n`, or answered its question; `why` — the words
   *  of the service that refused the write meanwhile (the epoch it named is not the store's). */
  itemsReborn = $state<{ bot: string; did: { what: 'closed' | 'answered'; n: number; title: string } | null; why: string | null } | null>(null);
  /** the words of the last refusal of an owner's write to a bot's item (`bot`, `n`): the card is read again after it, and
   *  if it is closed for another epoch, the panel says them with the rest */
  private refusal: { bot: string; n: number; why: string; at: number } | null = null;
  itemsRefused(bot: string, n: number, why: string) { this.refusal = { bot, n, why, at: Date.now() }; }
  /** A bot is shown: its copy is read, once — then by its signals */
  wantBotItems(id: string) { if (plainId(id) && !this.itemsAsked.has(id)) void this.loadBotItems(id); }
  /** One reading of a bot's copy at a time; a reason that comes meanwhile has one more follow it. A service from before
   *  the items answers 404: nothing new is drawn (`supported: null`), and the copy is not read again until the bot is
   *  shown again (such a service sends no signal of it); a failure on the way leaves the copy as it was. */
  async loadBotItems(id: string) {
    this.itemsAsked.add(id);
    if (this.itemsBusy.has(id)) { this.itemsAgain.add(id); return; }
    this.itemsBusy.add(id); this.itemsAgain.delete(id);
    try { const c = await itemsApi.list(id); this.botItems = { ...this.botItems, [id]: c }; this.itemsEpoch(id, c.epoch); }
    catch (e) { if ((e as { status?: number }).status === 404) { this.botItems = { ...this.botItems, [id]: NO_ITEMS }; this.itemsAsked.delete(id); this.itemsAgain.delete(id); } }
    finally { this.itemsBusy.delete(id); if (this.itemsAgain.has(id)) void this.loadBotItems(id); else ui.resolveWant(); }
  }
  /** a reading of a bot's copy was asked for and is not on its way: what came of it is all there is */
  itemsTried(id: string) { return this.itemsAsked.has(id) && !this.itemsBusy.has(id); }
  /** the hub says a bot's copy changed: read it, if the app holds it */
  botItemsChanged(id: string) { if (this.itemsAsked.has(id)) void this.loadBotItems(id); }
  // ---- the host's inbox (botInbox.ts): the records of each bot the owner looks at — those that wait and those not delivered, of all
  // its conversations, with the counts —, read when the bot is shown and again at its hub's signal `bot_inbox`. The signal is not
  // sent twice, and a snapshot of the tree is what the hub sends instead of the frames a client could not take: by a snapshot the
  // records of the bots shown now are read again, each not more often than once a minute — and at once when they were read before the
  // hub's socket came (back); without the hub — by the timer that reads the copies of the tasks. A service without the inbox —
  // nothing is read or drawn
  /** The service has the inbox: it names `bot_inbox` — the inbox's own word —, or, an older service, a feature built on the inbox:
   *  `workspace_wake` (the host wakes a workspace for a record of its inbox), `bot_account`. A service with `bot_pause` alone is
   *  taken as one without it: its prompt of before goes on working. And a service whose route of the records answered a bare 404
   *  has none, whatever its features let one guess (`inboxNone`): nothing more is asked of it, a message goes by the prompt of
   *  before, and the conversation of a stopped workspace promises no "I will start it and pass the message on" */
  hasInbox(): boolean { return (this.knows('bot_inbox') === true || this.knows('workspace_wake') === true || this.knows('bot_account') === true) && this.inboxNone !== this.featuresWord(); }
  /** the features the service names, as one word: what the app learnt of a service holds until it names others (another service) */
  private featuresWord(): string { const f = this.health?.features; return Array.isArray(f) ? [...f].sort().join(' ') : ''; }
  /** the features of the service whose route of a bot's records answered 404 with no words of its own — it has no such route; null —
   *  none did */
  private inboxNone = $state<string | null>(null);
  /** a route of the inbox answered 404 with no words of the service's own: it has no inbox — what the app held of it goes */
  noInboxRoute() { this.inboxNone = this.featuresWord(); this.inboxAsked.clear(); this.inboxAgain.clear(); this.inboxAt.clear(); this.botInbox = {}; }
  /** The service wakes a stopped workspace for the owner's word */
  wakes(): boolean { return this.knows('workspace_wake') === true; }
  /** Whether the service's verdict on the spending of a bot's workspace is said (`host_limit` of the bot's record): of a workspace
   *  that runs — always; of one that does not — only with a service that looks at it there too, once in 30 s, and sends the frame
   *  `bots` when the stop is put or lifted there (its sign is `bot_inbox` — both came together: a service from before asked the core
   *  about running workspaces alone, and a stopped one's verdict could be hours old). By the service's own word of the feature, not
   *  by `hasInbox` (which a bare 404 of the inbox's route turns off), and not by the verdict's age (`at`): the device's clock and the
   *  server's differ */
  spendSaid(running: boolean): boolean { return running || this.knows('bot_inbox') === true; }
  /** By bot: its records as last read */
  botInbox = $state<Record<string, InboxList>>({});
  /** the bots whose records the app holds and keeps by their signals */
  private inboxAsked = new Set<string>();
  private inboxBusy = new Set<string>();
  private inboxAgain = new Set<string>();
  /** by bot: when the last reading of its records began (ms) */
  private inboxAt = new Map<string, number>();
  /** the bots a place on the screen shows now, by place (`showBotInbox`) */
  private inboxShown = new Map<symbol, string[]>();
  private shownInbox(): Set<string> { const all = new Set<string>(); for (const l of this.inboxShown.values()) for (const id of l) all.add(id); return all; }
  /** A place on the screen shows these bots — the list of bots, the tree of "Work", a conversation's composer, the questions of
   *  "Inbox": their records are read — once, then by their signals — and count as shown until the place lets go (what is given
   *  back; an effect's cleanup) */
  showBotInbox(ids: readonly string[]): () => void {
    const key = Symbol('inbox'); const list = ids.filter(plainId);
    this.inboxShown.set(key, list);
    if (this.hasInbox()) for (const id of list) if (!this.inboxAsked.has(id)) void this.loadBotInbox(id);
    return () => { this.inboxShown.delete(key); };
  }
  /** One reading of a bot's records at a time; a reason that comes meanwhile has one more follow it. A failure leaves them as
   *  they were; 404 with the service's words — no such bot (forgotten), without — no route: the service has no inbox (`inboxNone` —
   *  no bot's records are asked of it any more, by a reading of the bots' list, a snapshot or a signal) */
  async loadBotInbox(id: string) {
    if (!this.hasInbox()) return;
    this.inboxAsked.add(id);
    if (this.inboxBusy.has(id)) { this.inboxAgain.add(id); return; }
    this.inboxBusy.add(id); this.inboxAgain.delete(id); this.inboxAt.set(id, Date.now());
    try { const l = listOf(await agents.botInbox(id)); if (l) this.botInbox = { ...this.botInbox, [id]: l }; }
    catch (e) {
      if ((e as { status?: number }).status === 404) {
        if ((e as Error).message === 'HTTP 404') this.noInboxRoute();
        else { if (id in this.botInbox) { const { [id]: _gone, ...rest } = this.botInbox; this.botInbox = rest; } this.inboxAsked.delete(id); this.inboxAgain.delete(id); }
      }
    }
    finally { this.inboxBusy.delete(id); if (this.inboxAgain.has(id)) void this.loadBotInbox(id); }
  }
  /** the hub says a bot's records changed: read them at once, if the app holds them */
  botInboxChanged(id: string) { if (this.inboxAsked.has(id)) void this.loadBotInbox(id); }
  /** The records the app holds, read again without a signal of theirs: of the bots shown now — `due` says which of them (all, when
   *  not given); those of a bot that is not shown are let go — no signal is followed for it, and it is read anew when it is shown
   *  again (what the app holds of it stands on the screen until then) */
  private rereadBotInbox(due?: (at: number) => boolean) {
    if (!this.hasInbox()) return;
    const shown = this.shownInbox();
    for (const id of [...this.inboxAsked]) {
      if (!shown.has(id)) { if (!this.inboxBusy.has(id)) this.inboxAsked.delete(id); }
      else if (!due || due(this.inboxAt.get(id) ?? 0)) void this.loadBotInbox(id);
    }
  }
  /** without the hub no signal comes: the records of the bots shown now are read again by the timer (App.svelte, with the copies of
   *  the bots' tasks) */
  refreshBotInbox() { this.rereadBotInbox(); }
  /** a snapshot of the tree came: the records of a bot shown now are read again when their last reading began before the hub's
   *  socket came (a signal sent meanwhile was lost), or a minute ago and more (a signal the hub skipped — an insurance, not a poll:
   *  the hub sends a snapshot every half a minute and with every change of the server's memory or of a wake, to every client) */
  private inboxBySnapshot() { const now = Date.now(); this.rereadBotInbox(at => at < this.hubOpenAt || now - at >= 60000); }
  /** A record an answer of the service gave — a send, "Retry" (`drop` — the card it closed), "Remove" — goes into its bot's
   *  records at once, before the signal's read: one closed leaves them */
  noteInbox(e: InboxEntry, drop: number | null = null) {
    const had = this.botInbox[e.bot]?.entries ?? [];
    const entries = had.filter(x => x.n !== e.n && x.n !== drop);
    if (e.state === 'waiting' || e.state === 'delivering' || e.state === 'queued' || e.state === 'failed') entries.push(e);
    entries.sort((a, b) => a.n - b.n);
    this.botInbox = { ...this.botInbox, [e.bot]: { entries, counts: countsOf(entries) } };
  }
  /** "Not delivered" of "Inbox" that the owner has just sent again or removed here, with when (ms): gone at once, and they do
   *  not come back with a frame put together before the press (`settleUndelivered`, as the answered questions) */
  inboxActed = $state<Record<string, number>>({});
  /** The cards "not delivered" of "Inbox" (the group `undelivered`), the newest first */
  get undelivered(): UndeliveredCard[] { const done = this.inboxActed; return this.hasInbox() ? undeliveredOf(this.inbox?.undelivered).filter(c => !done[c.key]) : []; }
  inboxActedOn(key: string) { this.inboxActed = { ...this.inboxActed, [key]: Date.now() }; this.syncBadge(); }
  private settleUndelivered(from: number) {
    const keys = new Set(undeliveredOf(this.inbox?.undelivered).map(c => c.key));
    const gone = Object.entries(this.inboxActed).filter(([k, at]) => from >= at && !keys.has(k)).map(([k]) => k);
    if (gone.length) this.inboxActed = Object.fromEntries(Object.entries(this.inboxActed).filter(([k]) => !gone.includes(k)));
  }
  /** The wake of a workspace as the tree has it (its project's `wake`); null — not said */
  wakeOf(ws: string): Wake | null { return wakeOf(this.project(ws)?.wake); }
  /** A wake the service said — the frame `workspace_wake`, an answer of the switch — goes into the workspace's project at once */
  putWake(ws: string, wake: unknown) {
    if (!this.ws || !wakeOf(wake) || !this.ws.projects.some(x => x.name === ws)) return;
    this.ws = { ...this.ws, projects: this.ws.projects.map(x => (x.name === ws ? { ...x, wake } : x)) };
  }
  // ---- where a bot's workers stand (`workers_progress` of "bot context", botProgress.ts): taken from every read of the context — the
  // panel's, and the ones asked for here for the bot whose workers are shown: when one of them wrote to its journal, changed its state, or
  // its process came or went (the tree's frames carry that: `workersSig`), not oftener than every `PROGRESS_GAP_MS`, and not while the tab
  // is hidden (once it is seen again). An agent from before sends no field: once that is known, nothing more is asked for it until its
  // workspace changes — started, reached again, its engines installed anew, the hub back (`wsStamp`); the panel's own reads go on as they
  // were, and say when that changes. With a service that names `bot_progress`, an adapter that counts its workers' progress
  // (`adapter.bot_progress` of the workspace's record) and a core that passes the route (no `progress: false`), where the workers stand
  // comes by the hub's frames `bot_progress` (`progressFrame`), and the context is not read for every line a worker writes: the first value
  // is the context's, read when a place shows it; then one read when a worker's state changes — it started, ended its turn, its process
  // came or went: a frame may be lost —, and one when a worker at work has written and no frame has come for `PROGRESS_SILENCE_MS` since
  // (again after as long, while it writes on and the frames stay silent). Anything else — the reads of before
  /** by bot: when it was read (ms) and the list; `list` null — the agent sends no field */
  progress = $state<Record<string, { at: number; list: WorkerProgress[] | null }>>({});
  /** the workers as the tree had them when the progress shown began to be read, by bot */
  private progressSig: Record<string, string> = {};
  /** an agent that answered without the field: the workspace as it was then (`wsStamp`), by bot */
  private progressNone: Record<string, string> = {};
  private progressFailed: Record<string, number> = {};
  /** by bot: when its context was last read with where its workers stand (ms) — the gap between two reads counts from it, not from a frame */
  private progressReadAt: Record<string, number> = {};
  /** by bot: the states of its workers (`statesOf`: no `last_seq`) as the tree had them when the context was last read for it */
  private progressStates: Record<string, string> = {};
  /** by bot: since when (ms) a worker at work has written what no frame and no read has told of yet (`atWorkOf` of the tree against the
   *  one of what was heard last) — the silence of the frames counts from it */
  private progressUnheard: Record<string, number> = {};
  /** The hub's frames bring where the workers of the bots of workspace `ws` stand: the service names `bot_progress`, its record of the
   *  workspace says an adapter that counts the progress and nothing against the route */
  progressFramed(ws: string | null | undefined): boolean { const p = ws ? this.project(ws) : null; return !!p && this.knows('bot_progress') === true && p.progress !== false && (adapterOf(p)?.bot_progress ?? 0) >= 1; }
  /** by bot: when the adapter had what is shown of where its workers stand (ms, the adapter's clock: `at` of a frame, `now.at` of the
   *  context; null — not said) */
  private progressAt: Record<string, number | null> = {};
  /** A frame `bot_progress` of the hub: where the workers of bot `id` stand now, read within bounds as the context's is (one of no known
   *  shape tells nothing). A read of the context begun before it does not put back what it had — unless its answer is newer by the adapter's
   *  clock; a frame older than what is shown by that clock tells nothing (`at` — when the adapter read it; one of them without its time — as
   *  before) */
  private progressFrame(id: string, raw: unknown, at?: unknown) {
    const b = this.bot(id); const list = workersProgress(raw);
    if (!b || list === null) return;
    const fAt = adapterMs(at); const shown = this.progressAt[id] ?? null;
    if (fAt != null && shown != null && fAt < shown) return;
    this.progressNo[id] = ++this.ctxNo; this.progressAt[id] = fAt; this.progressSig[id] = workersSig(this.botWorkers(b)); delete this.progressNone[id]; delete this.progressUnheard[id];
    this.progress = { ...this.progress, [id]: { at: Date.now(), list } };
    if (this.progressWant[id]) this.progressCheck(id);
  }
  private progressTimer: Record<string, ReturnType<typeof setTimeout>> = {};
  /** reads of a bot's context on their way, by bot and conversation: another asking meanwhile gets the same — unless it asks for
   *  one begun after it (`fresh`) */
  private ctxGoing: Record<string, Promise<PanelContext>> = {};
  /** the number of the last read of a context begun; by bot — the number of the read whose progress is kept: a read begun
   *  earlier that comes later does not put back what it had */
  private ctxNo = 0;
  private progressNo: Record<string, number> = {};
  /** "bot context" for a conversation of the bot (null — the common chat), one read at a time; where its workers stand comes with
   *  it. `fresh` — a read begun now, not the one on its way: the panel after the owner's own action (a text saved, a version
   *  brought back, a switch, a proposal, the sleep) — a read begun before it has the context of before it */
  botContextOf(id: string, thread: string | null = null, fresh = false): Promise<PanelContext> {
    const k = `${id}\n${thread ?? ''}`; const going = this.ctxGoing[k];
    if (going && !fresh) return going;
    const no = ++this.ctxNo;
    const b = untrack(() => this.bot(id)); const sig = b ? untrack(() => workersSig(this.botWorkers(b))) : ''; const stamp = this.wsStamp(b?.workspace);
    const read: Promise<PanelContext> = botCtx.context(id, thread)
      .then(c => {
        this.progressReadAt[id] = Date.now();
        // (a frame that came while it was on its way is kept — unless this answer is newer by the adapter's clock (`now.at` against the frame's
        // `at`); one it keeps leaves the states the read was made for not read: the next change or silence reads the context again)
        const cAt = c.now.at; const shown = this.progressAt[id] ?? null;
        if (no > (this.progressNo[id] ?? 0) || (cAt != null && shown != null && cAt > shown)) {
          this.progressStates[id] = statesOf(sig);
          this.progressNo[id] = Math.max(no, this.progressNo[id] ?? 0); this.progressAt[id] = cAt; this.progressSig[id] = sig; delete this.progressUnheard[id]; this.progress = { ...this.progress, [id]: { at: Date.now(), list: c.workers_progress } };
          if (c.workers_progress === null) this.progressNone[id] = stamp; else delete this.progressNone[id];
        }
        // (the copies the bot removed, as its diary has them: gone, when that is later than what else was said of them)
        this.noteCopies(id, copiesRemoved(c.diary_tail));
        // (what its diary says of its workers' going on after the limit or the pause)
        this.noteWorkersSaid(id, workersDiary(c.diary_tail));
        // (an older agent sends no `now.paused`: the owner's pause the record says does not hold there — by the workspace as it is now,
        // the bot's line says so)
        if (!c.now.pausedKnown) { if (this.pauseUnheld[id] !== stamp) this.pauseUnheld = { ...this.pauseUnheld, [id]: stamp }; }
        else if (id in this.pauseUnheld) { const rest = { ...this.pauseUnheld }; delete rest[id]; this.pauseUnheld = rest; }
        return c;
      })
      .finally(() => { if (this.ctxGoing[k] === read) delete this.ctxGoing[k]; });
    this.ctxGoing[k] = read;
    return read;
  }
  /** who shows where a bot's workers stand, by bot: how many places, and the workers as the last of them has them */
  private progressWant: Record<string, { n: number; sig: string }> = {};
  /** the bots whose progress is being read for those places */
  private progressGoing = new Set<string>();
  /** A place shows where the bot's workers stand (the section of bots, a worker's strip) while its workspace runs, the workers as
   *  `sig` says they are: where they stand is read again if it may have changed since — now, or once `PROGRESS_GAP_MS` has passed
   *  since the last read; a read that failed is asked again after `PROGRESS_RETRY_MS` — but not one the service refused for good
   *  (404: the bot is gone; 409: its workspace is stopped). Returns the release: with no place left, the bot's timers go */
  wantProgress(id: string, sig: string): () => void {
    if (!plainId(id)) return () => {};
    const w = (this.progressWant[id] ??= { n: 0, sig }); w.n++; w.sig = sig;
    // (what it reads is not what the place hangs on: the place asks again when its workers change, not when they are read)
    untrack(() => this.progressCheck(id));
    let gone = false;
    return () => {
      const x = this.progressWant[id]; if (gone || !x) return; gone = true;
      if (--x.n > 0) return;
      delete this.progressWant[id]; clearTimeout(this.progressTimer[id]); delete this.progressTimer[id];
    };
  }
  private progressCheck(id: string) {
    clearTimeout(this.progressTimer[id]); delete this.progressTimer[id];
    const w = this.progressWant[id];
    if (!w || this.progressGoing.has(id)) return;
    // a hidden tab reads nothing: seen again, it checks every bot shown (`watchSeen`)
    if (typeof document !== 'undefined' && document.visibilityState === 'hidden') { this.watchSeen(); return; }
    const p = this.progress[id]; const sig = w.sig;
    if (p && p.list !== null && this.progressFramed(this.bot(id)?.workspace)) {
      // the hub's frames bring it: nothing is read while the workers' states are those of the last read — unless one at work has written
      // what was not heard of (a frame, a read) for `PROGRESS_SILENCE_MS`: then once
      if (statesOf(sig) === this.progressStates[id]) {
        const wrote = atWorkOf(sig);
        if (!wrote || wrote === atWorkOf(this.progressSig[id] ?? '')) { delete this.progressUnheard[id]; return; }
        const silent = PROGRESS_SILENCE_MS - (Date.now() - (this.progressUnheard[id] ??= Date.now()));
        if (silent > 0) { this.progressTimer[id] = setTimeout(() => this.progressCheck(id), silent); return; }
      }
    } else if (p && (p.list === null ? this.progressNone[id] === this.wsStamp(this.bot(id)?.workspace) : sig === this.progressSig[id])) return;
    const failed = this.progressFailed[id] ?? 0; const readAt = this.progressReadAt[id] ?? 0;
    const wait = Math.max(p && readAt ? PROGRESS_GAP_MS - (Date.now() - readAt) : 0, failed ? PROGRESS_RETRY_MS - (Date.now() - failed) : 0);
    if (wait > 0) { this.progressTimer[id] = setTimeout(() => this.progressCheck(id), wait); return; }
    this.progressGoing.add(id);
    void this.botContextOf(id).then(() => { delete this.progressFailed[id]; this.progressGoing.delete(id); this.progressCheck(id); }, (e) => {
      this.progressFailed[id] = Date.now(); this.progressGoing.delete(id);
      const status = (e as { status?: number } | null)?.status;
      if (status !== 404 && status !== 409 && this.progressWant[id]) this.progressTimer[id] = setTimeout(() => this.progressCheck(id), PROGRESS_RETRY_MS);
    });
  }
  /** Where one worker of a bot stands, as last read; null — not known */
  progressOf(bot: string, worker: string): WorkerProgress | null { return this.progress[bot]?.list?.find(x => x.worker === worker) ?? null; }
  // ---- the copies of the repository the bots' workers work in (botCopies.ts): the Git panel's list of a repository's worktrees
  // (`GET …/git/worktrees?cwd=<main copy>` — `git status` in each of them), read while a worker's copy is shown and its workspace
  // runs: when one is shown, again when the record of a worker shown changes (not oftener than `WORKTREES_FRESH_MS`, the panel's
  // own pace), else once in `WORKTREES_IDLE_MS`, and only while the tab is seen — one timer for them all; kept with the time it
  // was read, forgotten when a read fails (a failure is kept a minute), one read at a time; and what each bot was told of its
  // copies, taken from its feed as it is read (Chat.svelte, `noteCopies`) and from the lines of its diary of the copies it
  // removed
  /** by `<workspace>\n<main copy>` */
  worktrees = $state<Record<string, Worktrees>>({});
  private wtAt: Record<string, number> = {};
  private wtFailed: Record<string, number> = {};
  private wtGoing: Record<string, Promise<void> | undefined> = {};
  /** who shows a copy of a repository now: by repository, each place with the record of its copy's worker (`workersSig`) */
  private wtWant = new Map<string, Map<number, string>>();
  /** the records the list was last read for, by repository */
  private wtSeen: Record<string, ReadonlySet<string>> = {};
  private wtToken = 0;
  private wtTimer: ReturnType<typeof setTimeout> | null = null;
  private wtSoon = false;
  /** A copy of the repository `main` of `project` is shown, its worker's record as `sig` says: the list is read as the place
   *  needs it (`wtTick`, once the places shown together have all said so). Returns the release */
  wantWorktrees(project: string, main: string, sig: string): () => void {
    const k = `${project}\n${main}`; const token = ++this.wtToken;
    let m = this.wtWant.get(k); if (!m) this.wtWant.set(k, (m = new Map()));
    m.set(token, sig);
    this.watchSeen(); this.wtLater();
    return () => { const x = this.wtWant.get(k); if (!x?.delete(token)) return; if (!x.size) this.wtWant.delete(k); this.wtLater(); };
  }
  private wtLater() { if (this.wtSoon) return; this.wtSoon = true; queueMicrotask(() => { this.wtSoon = false; this.wtTick(); }); }
  /** the lists due now are read; the one timer is set for the next one due — none while the tab is hidden (seen again, it ticks) */
  private wtTick() {
    if (this.wtTimer) { clearTimeout(this.wtTimer); this.wtTimer = null; }
    if (!this.wtWant.size || (typeof document !== 'undefined' && document.visibilityState === 'hidden')) return;
    const now = Date.now(); let next = Infinity;
    for (const [k, m] of this.wtWant) {
      if (this.wtGoing[k]) continue;
      const seen = this.wtSeen[k]; const changed = !seen || [...m.values()].some(s => !seen.has(s));
      const due = Math.max((this.wtAt[k] ?? 0) + (changed ? WORKTREES_FRESH_MS : WORKTREES_IDLE_MS), (this.wtFailed[k] ?? 0) + ENGINES_RETRY_MS);
      if (due <= now) this.readWorktrees(k, new Set(m.values()));
      else next = Math.min(next, due);
    }
    if (next < Infinity) this.wtTimer = setTimeout(() => { this.wtTimer = null; this.wtTick(); }, next - now);
  }
  private readWorktrees(k: string, sigs: ReadonlySet<string>) {
    const [project, main] = k.split('\n');
    const read: Promise<void> = api.gitWorktrees(project, main)
      // (the workspace's word: only items of a known shape, within bounds)
      .then(r => { const at = Date.now(); this.wtAt[k] = at; delete this.wtFailed[k]; const list = Array.isArray(r?.worktrees) ? (r.worktrees as unknown[]).map(listed).filter((x): x is Listed => !!x) : []; this.worktrees = { ...this.worktrees, [k]: { at, list } }; },
        // (a list that cannot be read again is not said as now: it is forgotten)
        () => { this.wtFailed[k] = Date.now(); if (this.worktrees[k]) { const { [k]: _gone, ...rest } = this.worktrees; this.worktrees = rest; } })
      .finally(() => { this.wtSeen[k] = sigs; if (this.wtGoing[k] === read) delete this.wtGoing[k]; this.wtTick(); });
    this.wtGoing[k] = read;
  }
  private seenWatched = false;
  /** The tab seen again: what waited for it is read */
  private watchSeen() {
    if (this.seenWatched || typeof document === 'undefined') return;
    this.seenWatched = true;
    document.addEventListener('visibilitychange', () => { if (document.visibilityState === 'hidden') return; this.wtTick(); for (const id of Object.keys(this.progressWant)) this.progressCheck(id); for (const id of this.cpWant.keys()) this.cpCheck(id); });
  }
  worktreesOf(project: string, main: string): Worktrees | null { return this.worktrees[`${project}\n${main}`] ?? null; }
  /** by bot, by copy: the latest answer about it its feed has shown here */
  copiesSaid = $state<Record<string, Record<string, CopySaid>>>({});
  noteCopies(bot: string, list: readonly CopySaid[]) {
    const had = this.copiesSaid[bot] ?? {}; let next: Record<string, CopySaid> | null = null;
    for (const c of list) if (!had[c.name] || had[c.name].at < c.at) (next ??= { ...had })[c.name] = c;
    if (next) this.copiesSaid = { ...this.copiesSaid, [bot]: next };
  }
  // ---- the adapter's own look at a bot's copies (botCopies.ts `copiesLook`): with a service that names `bot_copies` and an adapter
  // that looks (`adapter.bot_copies` of the workspace's record) the copies are read by `GET /bots/{id}/copies` — whatever the bot's
  // engine, whatever its feed has shown here —: when a place shows them, and again when the record of a worker in a copy changes (not
  // oftener than `COPIES_FRESH_MS`: the adapter keeps its answer that long), only while the tab is seen; never by a timer of its own —
  // nothing changed, nothing is read. Anything else: what the bot was told, as before
  /** by bot: the last look and what came of the last read */
  botCopies = $state<Record<string, CopiesKept>>({});
  /** who shows a bot's copies now: by bot, each place with the records of the workers it shows (its words, the workspace's stamp before them) */
  private cpWant = new Map<string, Map<number, string>>();
  /** the records the copies were last read for, by bot */
  private cpSeen: Record<string, ReadonlySet<string>> = {};
  private cpAt: Record<string, number> = {};
  private cpFailed: Record<string, number> = {};
  private cpGoing = new Set<string>();
  private cpTimer: Record<string, ReturnType<typeof setTimeout>> = {};
  private cpSoon = new Set<string>();
  /** the workspace of the bot whose copies are wanted */
  private cpWs: Record<string, string> = {};
  /** by bot: the route answered 502 — when (ms), and the adapter's levels of the workspace then */
  cpNoRoute = $state<Record<string, { at: number; levels: string }>>({});
  /** The route of a bot's copies is read for the bots of workspace `ws` */
  copiesRouted(ws: string | null | undefined): boolean { const p = ws ? this.project(ws) : null; return !!p && this.knows('bot_copies') === true && (adapterOf(p)?.bot_copies ?? 0) >= 1; }
  /** the adapter's levels of workspace `ws` as one word: a change of them asks a route that answered 502 again at once */
  private adapterLevels(ws: string | null | undefined): string { const a = adapterOf(ws ? this.project(ws) : null); return a ? [a.bot_pause, a.bot_inbox, a.bot_host_limit, a.bot_account, a.bot_progress, a.bot_copies].join(',') : ''; }
  /** The route of bot `id`'s copies answered 502 and the adapter's levels of its workspace `ws` are the same since: a core of before (its "not
   *  found" is 502) or an adapter that did not answer — the app cannot tell them apart, so the copies go the way of before (the Git panel's
   *  list and what the bot was told, never "no data"), and the route is asked again once in `COPIES_NO_ROUTE_MS` while they are shown */
  copiesUnrouted(id: string, ws: string | null | undefined): boolean { const n = this.cpNoRoute[id]; return !!n && n.levels === this.adapterLevels(ws); }
  /** A place shows copies of bot `id` (of workspace `ws`, which runs), the records of the workers it shows as `sig` says (`workersSig`,
   *  the directory of each before it: `<cwd>|<sig>`): the copies are read if they were not read for these states and directories, or a
   *  worker at work has written since and a minute has passed (`cpCheck`). Returns the release */
  wantCopies(id: string, ws: string, sig: string): () => void {
    if (!plainId(id)) return () => {};
    const token = ++this.wtToken; this.cpWs[id] = ws;
    let m = this.cpWant.get(id); if (!m) this.cpWant.set(id, (m = new Map()));
    m.set(token, `${this.wsStamp(ws)}|${sig}`);
    // (once the places shown together have all said so: one read for them all)
    if (!this.cpSoon.has(id)) { this.cpSoon.add(id); queueMicrotask(() => { this.cpSoon.delete(id); this.cpCheck(id); }); }
    // (no place shows them any more: shown again, they are read again — the owner may have merged a copy in the Git panel meanwhile)
    return () => { const x = this.cpWant.get(id); if (!x?.delete(token)) return; if (!x.size) { this.cpWant.delete(id); clearTimeout(this.cpTimer[id]); delete this.cpTimer[id]; queueMicrotask(() => { if (!this.cpWant.has(id)) delete this.cpSeen[id]; }); } };
  }
  private cpCheck(id: string) {
    clearTimeout(this.cpTimer[id]); delete this.cpTimer[id];
    const m = this.cpWant.get(id);
    if (!m?.size || this.cpGoing.has(id)) return;
    if (typeof document !== 'undefined' && document.visibilityState === 'hidden') { this.watchSeen(); return; }
    const seen = this.cpSeen[id]; const sigs = new Set(m.values()); const levels = this.adapterLevels(this.cpWs[id]);
    // (the route answered 502: whatever the records do, it is asked again once in five minutes — at once when the adapter's levels change)
    const nr = this.cpNoRoute[id];
    if (nr) { const due = nr.levels === levels ? nr.at + COPIES_NO_ROUTE_MS : 0; if (due > Date.now()) { this.cpTimer[id] = setTimeout(() => this.cpCheck(id), due - Date.now()); return; } }
    else {
      // (what changes the copies is a worker's state — it starts, ends its turn, its process comes or goes — or its directory: read for it
      // not oftener than once in 10 s; what a worker at work writes in a long turn reads them again once a minute at most, while they are
      // shown — not every event of its journal)
      const states = new Set([...(seen ?? [])].map(statesOf));
      const changed = !seen || [...sigs].some(s => !states.has(statesOf(s)));
      const wrote = !changed && [...sigs].some(s => !seen!.has(s) && atWorkOf(s.slice(s.lastIndexOf('|') + 1)) !== '');
      if (!changed && !wrote) return;
      // (a read that failed is not asked again at once, whatever changes: an adapter or a core from before answers the same)
      const due = Math.max((this.cpAt[id] ?? 0) + (changed ? COPIES_FRESH_MS : COPIES_BUSY_MS), (this.cpFailed[id] ?? 0) + ENGINES_RETRY_MS);
      if (due > Date.now()) { this.cpTimer[id] = setTimeout(() => this.cpCheck(id), due - Date.now()); return; }
    }
    this.cpGoing.add(id);
    const had = this.botCopies[id]?.look ?? null;
    void agents.botCopies(id)
      .then(r => { const look = copiesLook(r, Date.now() / 1000); delete this.cpFailed[id]; this.botCopies = { ...this.botCopies, [id]: look ? { look, state: 'ok' } : { look: had, state: 'none' } }; if (this.cpNoRoute[id]) { const { [id]: _was, ...rest } = this.cpNoRoute; this.cpNoRoute = rest; } },
        // (409 — the workspace is stopped: the last look stays, said with its time; 502 — no route, or no answer: the way of before, the
        // route asked again in five minutes; anything else — no data, the last look kept the same way)
        (e) => {
          const status = (e as { status?: number } | null)?.status;
          if (status === 502) { this.cpNoRoute = { ...this.cpNoRoute, [id]: { at: Date.now(), levels } }; this.botCopies = { ...this.botCopies, [id]: { look: had, state: 'none' } }; return; }
          this.cpFailed[id] = Date.now(); this.botCopies = { ...this.botCopies, [id]: { look: had, state: status === 409 ? 'stopped' : 'none' } };
        })
      .finally(() => { this.cpAt[id] = Date.now(); this.cpSeen[id] = sigs; this.cpGoing.delete(id); this.cpCheck(id); });
  }
  /** A copy of bot `b` as the owner is told of it (botCopies.ts): where the route is read — by the adapter's look (its branch, whether it
   *  holds changes not committed now, whether it is gone), by its last look with its time, else by what the bot was told, "no data" when
   *  nothing is known where something should be (`copyKnown`) —; elsewhere by the Git panel's list and what the bot was told, as before */
  copyShown(b: { id: string; workspace: string }, at: CopyAt): CopyView & Pick<CopyKnown, 'by' | 'none'> {
    const told = this.copiesSaid[b.id]?.[at.name] ?? null;
    if (!this.copiesRouted(b.workspace) || this.copiesUnrouted(b.id, b.workspace)) return { ...copyView(at, this.worktreesOf(b.workspace, at.main), told), by: told ? 'told' : null, none: false };
    const p = this.project(b.workspace); const k = copyKnown(this.botCopies[b.id], told, at.name, p?.status === 'running' && p.reachable !== false);
    return { ...copyView(at, null, k.said), dirty: k.by === 'look' && k.said && !k.said.gone ? (k.said.uncommitted ?? 0) > 0 : null, by: k.by, none: k.none };
  }
  // ---- what the bot was told of its workers' going on after the limit or the pause (botPause.ts `workersTold`,
  // `workersDiary`): from its feed shown on this device and from the diary of every read of its context
  /** by bot, by worker: the latest word */
  workersSaid = $state<Record<string, Record<string, WorkerSaid>>>({});
  /** the bots whose workspace's agent sent no `now.paused` in the last read of their context (an older one), with the workspace
   *  as it was then (`wsStamp`): the owner's pause does not hold there */
  pauseUnheld = $state<Record<string, string>>({});
  noteWorkersSaid(bot: string, list: readonly WorkerSaid[]) {
    const had = this.workersSaid[bot] ?? {}; let next: Record<string, WorkerSaid> | null = null;
    for (const w of list) if (!had[w.worker] || had[w.worker].at < w.at || (had[w.worker].at === w.at && had[w.worker].kind !== w.kind)) (next ??= { ...had })[w.worker] = w;
    if (next) this.workersSaid = { ...this.workersSaid, [bot]: next };
  }
  // ---- the ledger of a bot's requests (botRequests.ts `ledgerOf`) — read while "Work" shows the bot, again at the hub's word of the bots or of the
  // bot's jobs and when a line of a request comes into a conversation of the bot the app reads; no timer. A newer service (`requestEvents`): at the
  // hub's word of a row of the bot's ledger (`bot_request`) instead of the lines — one read an event. One read a bot at a time: what asks meanwhile
  // reads once more after it; what asks within `LEDGER_GATHER_MS` is one read (…and the host's limits its last good read said — null when it said
  // none)
  botLedger = $state<Record<string, { rows: LedgerRow[]; at: number; err: string; loading: boolean; limits: Limits | null }>>({});
  private ledgerViews = new Map<string, number>();
  private ledgerBusy = new Set<string>(); private ledgerAgain = new Set<string>();
  watchLedger(id: string): () => void {
    this.ledgerViews.set(id, (this.ledgerViews.get(id) ?? 0) + 1); void this.loadLedger(id);
    return () => { const n = (this.ledgerViews.get(id) ?? 1) - 1; if (n > 0) this.ledgerViews.set(id, n); else this.ledgerViews.delete(id); };
  }
  private ledgerSoon = new Map<string, ReturnType<typeof setTimeout>>();
  requestsChanged(id: string) {
    if (!this.ledgerViews.get(id) || this.ledgerSoon.has(id)) return;
    this.ledgerSoon.set(id, setTimeout(() => { this.ledgerSoon.delete(id); if (this.ledgerViews.get(id)) void this.loadLedger(id); }, LEDGER_GATHER_MS));
  }
  /** A row of bot `id` appeared or changed: its ledger shown is read again — and the ledger shown of another bot of the same workspace that says the
   *  limits: the counters of a workspace (`workspace_day`, `workspace_hour`) are all its bots' together. A bot the app does not know, a bot of
   *  another workspace, a ledger with no limits — nothing read */
  requestsOfWorkspace(id: string) {
    const ws = this.bot(id)?.workspace;
    for (const shown of this.ledgerViews.keys()) if (shown === id || (!!ws && !!this.botLedger[shown]?.limits && this.bot(shown)?.workspace === ws)) this.requestsChanged(shown);
  }
  /** "Work" shows the bot's ledger now: the call reads the tails of its conversations for it then, its calls off too (botCalls.svelte.ts) */
  ledgerShown(id: string): boolean { return (this.ledgerViews.get(id) ?? 0) > 0; }
  private ledgersChanged() { for (const id of this.ledgerViews.keys()) this.requestsChanged(id); }
  async loadLedger(id: string) {
    if (this.ledgerBusy.has(id)) { this.ledgerAgain.add(id); return; }
    this.ledgerBusy.add(id); const was = this.botLedger[id];
    this.botLedger[id] = { rows: was?.rows ?? [], at: was?.at ?? 0, err: was?.err ?? '', loading: true, limits: was?.limits ?? null };
    try { const r = await agents.botRequests(id); this.botLedger[id] = { rows: ledgerOf(r), at: Date.now(), err: '', loading: false, limits: limitsOf(r) }; }
    catch (e) { this.botLedger[id] = { rows: was?.rows ?? [], at: was?.at ?? 0, err: e instanceof Error ? e.message : String(e), loading: false, limits: was?.limits ?? null }; }
    finally { this.ledgerBusy.delete(id); if (this.ledgerAgain.delete(id) && this.ledgerViews.get(id)) void this.loadLedger(id); }
  }
  /** The service knows `feature` (its health names it in `features`): true, false; null — not known yet (no health read) */
  knows(feature: string): boolean | null { const h = this.health; const list = h?.features; return Array.isArray(list) ? list.includes(feature) : h?.ok ? false : null; }
  /** The service tells the apps of every row of a bot's ledger of the requests that appeared or changed — the hub's `bot_request` (it names
   *  `bot_request_events` with `bot_requests` alone). Then no conversation's journal is read for the requests: the calls
   *  (botCalls.svelte.ts) and the ledgers shown go by the event */
  requestEvents(): boolean { return this.knows('bot_requests') === true && this.knows('bot_request_events') === true; }
  /** The sets of drawn characters the bot's form offers, by what the service takes (bots.ts `offeredSets`: "Animals" only for
   *  a service that names `avatar_beasts`) */
  faceSets(): readonly FaceSet[] { return offeredSets(this.knows('avatar_beasts')); }
  /** A set the service is known not to take — its health is read and the set is not offered (the animals on a service of before): a bot
   *  whose avatar is of it is refused any change, the whole record being checked, until another avatar is chosen; the field of the
   *  avatar says so (BotAvatarField.svelte). Not known yet is not taken for no. */
  faceSetRefused(set: FaceSet): boolean { return this.knows('avatar_beasts') !== null && !this.faceSets().includes(set); }
  /** every copy the app holds, read again */
  refreshBotItems() { for (const id of this.itemsAsked) void this.loadBotItems(id); }
  /** The epoch of a bot's store as an answer gives it, against the card the owner has open. Another epoch than the one
   *  the card was opened under — the store was born anew, and its number is another item's now: the card is closed, and
   *  the panel says why — with the words of a refusal of the owner's write to that card, if one came just before. A card
   *  opened while the store had none (a file of an earlier adapter, not written since) takes the first one that comes: it
   *  is the same store, written for the first time. `did` — the owner's write that reached the new store: what it did to
   *  which item there. Returns whether the card stays. */
  itemsEpoch(id: string, epoch: string | null, did: { what: 'closed' | 'answered'; item: Item | null } | null = null): boolean {
    const card = ui.botItem;
    if (!card || card.bot !== id || !epoch) return true;
    if (!card.epoch) { ui.botItem = { ...card, epoch }; return true; }
    if (card.epoch === epoch) return true;
    const r = this.refusal; this.refusal = null;
    ui.botItem = null;
    this.itemsReborn = { bot: id, did: did?.item ? { what: did.what, n: did.item.n, title: did.item.title } : null, why: r && r.bot === id && r.n === card.n && Date.now() - r.at < 60000 ? r.why : null };
    return false;
  }
}
export const data = new Data();

// ---------- UI ----------
class Ui {
  section = $state<Section>('work');
  view = $state<'code' | 'thread'>(phone() ? 'thread' : 'code');
  cols = $state<0 | 1 | 2 | 3>(0);
  /** How the canvas is arranged: "Manual" — the owner's own order and frames, the canvas as it was —, "By status", "By workspace"
   *  (canvasBoards.ts). The device keeps it (`agents.ui`), the layout of the core does not: the contract with the core is as it was */
  canvasBy = $state<CanvasBy>('own');
  sel = $state<Ref | null>(null);
  cards = $state<Card[]>([]);
  groups = $state<Record<string, string[]>>({});
  closed = $state<Record<string, boolean>>({});
  /** Expanded session lists of a workspace (by default the last LIMIT by activity are shown). */
  more = $state<Record<string, boolean>>({});
  cardTab = $state<Record<string, string>>({});
  // (a fold: the inspector does not stand beside the conversation there; App.svelte shuts it when the screen folds)
  inspector = $state(!narrow() && !fold.span);
  popen = $state(false);
  filter = $state<'all' | 'new' | 'live' | 'wait'>('all');
  q = $state('');
  flash = $state('');
  settingsTab = $state('accounts');
  /** Workspace to open in the MCP tab of "Settings" (the composer chip) */
  mcpWs = $state<string | null>(null);
  /** The "Agents" section: the tab and the selected card; the "Chat" section: the
   *  selected chat. */
  routinesTab = $state<'agents' | 'routines' | 'runs' | 'skills'>('agents');
  routinesSel = $state<string | null>(null);
  chatSel = $state<string | null>(null);
  /** The section of bots: its place, the chosen bot and what of it is open (`chat` — its common chat, otherwise the session id
   *  of a conversation open next to it or of a worker); on the phone the list and the conversation are two screens. The bot's
   *  views are below (`botMain`); the page of a new bot — `botNew`. */
  botsTab = $state<BotsTab>('bots');
  /** The place of the workflows an address asks for — a push, a card of "Inbox", the head of a step's chat: the page of the workflows takes it once it is on the
   *  screen (flow/FlowPage.svelte), whatever it takes to load it */
  flowWant = $state.raw<Place | null>(null);
  openFlow(p: Place) { this.section = 'routines'; this.botsTab = 'flows'; this.popen = false; this.flowWant = p; }
  /** The room that is open in the section of bots; null — a bot, or nothing. A room and a bot are never open together: `botSel` stays under it, and the bot is there
   *  again when the owner comes back to him */
  roomSel = $state<string | null>(null);
  /** The form of a new room is open in the main area: the workspace it begins with */
  roomNew = $state<{ workspace: string | null } | null>(null);
  /** A room, or the form of a new one, has the place of the chosen bot. (A service put back to one from before the rooms: it has not; not known yet is not "no") */
  get roomOn(): boolean { return (!!this.roomSel || !!this.roomNew) && data.knows('bot_rooms') !== false; }
  /** Where in that room he is led: line `n` of its feed — a hit of the search —, its schedule, its panel. The room takes it once it is there (rooms/RoomView.svelte) */
  roomTo = $state.raw<{ id: string; n?: number; page?: 'jobs' | 'members' } | null>(null);
  openRoom(id: string, to?: { n?: number; page?: 'jobs' | 'members' }) { if (!plainId(id)) return; this.section = 'routines'; this.botsTab = 'bots'; this.botNew = null; this.roomNew = null; this.popen = false; this.roomSel = id; this.roomTo = to ? { id, ...to } : null; if (phone()) this.botView = 'chat'; }
  /** …and left: the bot that was open before is there again, on a phone the list */
  leaveRoom() { this.roomSel = null; this.roomNew = null; this.botView = 'list'; }
  /** A bot's place in a room is opened as the room, wherever the way to it begins — a card of "Inbox", a push, a line of the bot's chat (`goto`; no list has it, so
   *  `open`, the way of the lists, need not ask); false — an ordinary chat, or a room that is gone: then the chat itself is shown, read only (Chat.svelte `room`) */
  private toRoom(r: Ref): boolean { const room = r.kind === 'session' ? data.roomOf(r.project, r.id) : null; if (room) this.openRoom(room); return !!room; }
  botSel = $state<string | null>(null);
  botSub = $state<string>('chat');
  botView = $state<'list' | 'chat'>('list');
  /** The view the main area shows — the conversation (`chat`: whichever of its own tabs — the chat, its files, a worker's terminal…) or
   *  one of the bot's —; the views pinned beside the conversation, one choice for every bot (the device keeps it); the width the owner
   *  gave a panel, by view (none — the layout's); the panels that stand now (Bots.svelte measures it); a panel asked to take the
   *  keyboard's focus at its title */
  botMain = $state<BotMain>('chat');
  botPinned = $state<BotPane[]>(readPinned());
  botPaneW = $state<Partial<Record<BotPane, number>>>(readPaneW());
  botDocked = $state<BotPane[]>([]);
  botFocus = $state<{ view: BotPane; n: number } | null>(null);
  /** Show a view of the bot that is open — the one way the menus, a task's line, a question of "Inbox" and the links of the views go to
   *  one: a view that stands as a panel takes the focus at its title (else the press would look as if it did nothing), any other opens
   *  in the main area; `chat` — the conversation that is open */
  showBotView(v: BotMain) {
    if (v !== 'chat' && this.botDocked.includes(v)) { this.botFocus = { view: v, n: (this.botFocus?.n ?? 0) + 1 }; return; }
    this.botMain = v;
  }
  /** Pin a view beside the conversation or take it back to the tabs; `forget` — and forget the width given to it (the panel's "remove";
   *  the menu of what is pinned keeps it) */
  pinBotPane(v: BotPane, on: boolean, forget = false) {
    this.botPinned = on ? [...this.botPinned.filter(x => x !== v), v] : this.botPinned.filter(x => x !== v);
    try { localStorage.setItem('agents.botPanes', JSON.stringify(this.botPinned)); } catch {}
    if (forget && this.botPaneW[v]) { const rest = { ...this.botPaneW }; delete rest[v]; this.setBotPaneW(rest); }
  }
  setBotPaneW(w: Partial<Record<BotPane, number>>) { this.botPaneW = w; try { if (Object.keys(w).length) localStorage.setItem('agents.botPaneW', JSON.stringify(w)); else localStorage.removeItem('agents.botPaneW'); } catch {} }
  /** A tab a conversation's pane is to show (`project:id`): "Open in the Git panel" of a worker's copy — the pane takes it once
   *  it is shown (SessionPane.svelte), and keeps that tab as its own from then */
  paneTab = $state<{ key: string; tab: string } | null>(null);
  /** Show a conversation on one of its tabs: its pane switches to it, and one shown later opens on it. `bot` — the conversation is
   *  that bot's worker: it is opened in the section of bots, in the main area */
  openPane(project: string, id: string, tab: string, bot?: string) {
    try { localStorage.setItem(`cloudos.agents.tab.${project}:${id}`, tab); } catch {}
    this.paneTab = { key: `${project}:${id}`, tab };
    if (bot) this.openBot(bot, id);
  }
  /** A file or a folder an answer names that "Files" of its chat (`project:id`) is to show: taken once by the tab, or by the panel beside a bot's chat, as soon as it
   *  stands (WsFiles.svelte). `bot` — it is the main chat of that bot, and it is opened first (from his place in a room, which has no tabs) */
  fileAt = $state<{ key: string; path: string; dir: boolean } | null>(null);
  showFile(project: string, id: string, path: string, dir: boolean, bot?: string) {
    this.fileAt = { key: `${project}:${id}`, path, dir };
    if (!bot && this.section === 'routines' && this.botDocked.includes('files')) this.botFocus = { view: 'files', n: (this.botFocus?.n ?? 0) + 1 };
    else { this.openPane(project, id, 'files'); if (bot) this.openBot(bot); }
  }
  /** The card of an item open on the panel "Work": whose, its number, and the epoch of the store it was opened under (null —
   *  the store had none yet). A number means one item only within one epoch (`data.itemsEpoch`). */
  botItem = $state<{ bot: string; n: number; epoch: string | null } | null>(null);
  /** The page "New bot" is open in the main area of the section of bots (before it — a dialog over the app, BotLayer.svelte): `workspace` —
   *  the one it opens with (the bot that was open's); null — closed. The bot that was open stays chosen under it: "Cancel" goes back to
   *  it. Its draft is BotForm.svelte's (`NEW_BOT`) */
  /** (`template` — the template the form is opened with: an id, null — "Blank bot"; none — the form as it was left) */
  botNew = $state<{ workspace: string | null; template?: string | null; press?: number } | null>(null);
  chatSelection = $state<Record<'simple' | 'advanced', string | null>>({ simple: null, advanced: null });
  /** Engine of the "Chat" section: simple (API) or advanced (scratch) — the switch in the
   *  panel */
  chatEngine = $state<'simple' | 'advanced'>('simple');
  /** Jump to a message from the search results: the chat loads the history and highlights `.m.hit` */
  focusSeq = $state<{ id: string; seq: number } | null>(null);
  /** a subagent's row of the tree asks the conversation (`id`) to open that subagent's own feed (`call` — its spawn call) */
  openAgent = $state<{ id: string; call: string } | null>(null);
  focusMid = $state<{ chat: string; mid: string } | null>(null);
  period = $state(1);
  private layoutLoaded = false;
  private lastSaved = '';
  private saveT: ReturnType<typeof setTimeout> | undefined;
  constructor() {
    if (typeof matchMedia === 'function') { const m = matchMedia('(max-width: 599px)'); try { m.addEventListener('change', () => { this.isPhone = m.matches; }); } catch {} }
    if (typeof matchMedia === 'function') { const m = matchMedia('(pointer: coarse)'); try { m.addEventListener('change', () => { this.coarse = m.matches; }); } catch {} }
    // the phone's keyboard: App.svelte puts `kbd` on the root while the visual viewport is shrunk by it
    if (typeof MutationObserver === 'function' && typeof document !== 'undefined') { const root = document.documentElement; new MutationObserver(() => { const k = root.classList.contains('kbd'); if (k !== this.kbd) this.kbd = k; }).observe(root, { attributes: true, attributeFilter: ['class'] }); }
    if (typeof matchMedia === 'function') { const m = matchMedia('(max-width: 1099px)'); try { m.addEventListener('change', () => { this.isNarrow = m.matches; }); } catch {} }
    try {
      const u = JSON.parse(ls('agents.ui') || '{}');
      this.canvasBy = canvasBy(u.canvasBy);
      if (u.view && !phone()) this.view = u.view; if (plainRef(u.sel)) this.sel = u.sel; if (u.cols != null) this.cols = u.cols; if (u.closed) this.closed = u.closed; if (u.cardTab) this.cardTab = u.cardTab;
      if (Array.isArray(u.cards)) this.cards = (u.cards as Card[]).filter(plainRef).map(normCard); if (u.groups) this.groups = u.groups; if (u.settingsTab) this.settingsTab = u.settingsTab; if (u.routinesTab) this.routinesTab = u.routinesTab; if (u.chatSel) this.chatSel = u.chatSel; if (u.chatEngine === 'simple' || u.chatEngine === 'advanced') this.chatEngine = u.chatEngine;
      if (u.sideTab === 'preview' || u.sideTab === 'inspector' || u.sideTab === 'browser') this.sideTab = u.sideTab;
      if (plainId(u.roomSel)) this.roomSel = u.roomSel;
      if (typeof u.botSel === 'string') this.botSel = u.botSel; if (typeof u.botSub === 'string' && u.botSub) this.botSub = u.botSub;
      if (u.chatSelection) this.chatSelection = { simple: u.chatSelection.simple ?? null, advanced: u.chatSelection.advanced ?? null };
      else this.chatSelection[this.chatEngine] = this.chatSel;
    } catch {}
    this.applyUrl();
  }
  /** URL parameters from shortcuts, notifications and share_target: parsed once and removed from the address bar.
   * open=<project>/<id> — a conversation in Thread; section=inbox|chat|models|settings[&tab=…]; new=1 — the "+" menu of the
   * first workspace; share=<id> — pick up what was shared into the draft */
  wantNew = $state(false);
  shareId = $state<string | null>(null);
  applyUrl(href?: string) {
    if (typeof location === 'undefined') return;
    try {
      const u = new URL(href ?? location.href); const q = u.searchParams; let touched = false;
      const open = q.get('open'); if (open) { const i = open.indexOf('/'); if (i > 0 && plainId(open.slice(0, i)) && plainId(open.slice(i + 1))) { this.sel = { project: open.slice(0, i), kind: 'session', id: open.slice(i + 1) }; this.section = 'work'; this.view = 'thread'; touched = true;
        // (a conversation of a bot that "Work" has nothing to show of — its workspace does not run — opens in the section of bots)
        this.wantConv = { project: open.slice(0, i), session: open.slice(i + 1), at: Date.now() };
        // a push of a bot's question names its task too: the card takes the conversation's place when the copy agrees
        const n = q.get('item'); const ep = q.get('epoch');
        this.wantItem = n && /^[1-9]\d{0,8}$/.test(n) ? { project: open.slice(0, i), session: open.slice(i + 1), n: Number(n), epoch: ep && /^[A-Za-z0-9]{1,64}$/.test(ep) ? ep : null, at: Date.now() } : null; } }
      const sec = q.get('section'); if (sec && ['work', 'inbox', 'chat', 'routines', 'models', 'settings', 'bots'].includes(sec)) { this.section = (sec === 'bots' ? 'routines' : sec) as Section; touched = true; }
      //  a workflow, a run of it, a step of the run: a push of a workflow carries no `project` and `id`, so its address is what opens it
      const place = readPlace(q); if (place) { this.openFlow(place); touched = true; }
      //  a room of the bots: what a push of a room, and of a request for leave in one, leads to
      const room = readRoom(q); if (room) { this.openRoom(room); touched = true; }
      const tab = q.get('tab'); if (tab && this.section === 'settings') { this.settingsTab = tab; touched = true; }
      if (q.get('new') === '1') { this.section = 'work'; this.wantNew = true; touched = true; }
      const share = q.get('share'); if (share) { this.shareId = share; touched = true; }
      for (const k of ['open', 'section', 'tab', 'new', 'share', 'src', 'item', 'epoch', 'flow', 'run', 'step', 'room']) if (q.has(k)) { q.delete(k); touched = true; }
      if (touched && !href) { history.replaceState(null, '', u.pathname + (q.toString() ? `?${q}` : '') + u.hash); }
    } catch {}
    if (href) this.resolveWant();
  }
  /** A push of a bot's question opens its task (`?open=<ws>/<conversation>&item=<n>&epoch=<epoch>`): the conversation is
   *  opened as any push opens one, and the task's card takes its place once this bot's copy says the number is that task —
   *  the copy's epoch the same as the address's (none in both: a store without one). On a cold start the decision waits for
   *  the bots and for the copy of this bot to be read (a minute at most); another epoch, no such task, a copy that cannot be
   *  read, a conversation of no bot — the conversation stays. Called when the bots or a copy are read. */
  wantItem: { project: string; session: string; n: number; epoch: string | null; at: number } | null = null;
  /** A push opens a conversation (`?open=<ws>/<conversation>`, the worker's message `open`) in "Work", as its thread. One of a bot —
   *  its common chat, a conversation open next to it, by the bot's record — whose workspace does not run is no row of the tree, and
   *  "Work" has nothing to show of it ("Pick a session"): with the host's inbox such a conversation stands in the section of bots
   *  with its composer, and the push "not delivered" names exactly it — it is opened there. Decided once the bots, the service's
   *  features and a tree that is not the device's copy of before are read (a minute at most), and only while the owner is still at
   *  what the push opened; a conversation the tree has stays in "Work", as before. */
  wantConv: { project: string; session: string; at: number } | null = null;
  /** …the same of a push pressed while the app is open (the worker's message `open` with the push's `project` and `id`) */
  openPushed(project: string, id: string) { if (this.toRoom({ project, kind: 'session', id })) return; this.sel = { project, kind: 'session', id }; this.section = 'work'; this.view = 'thread'; this.wantConv = { project, session: id, at: Date.now() }; this.resolveWant(); }
  private resolveConv() {
    const c = this.wantConv; if (!c) return;
    const at = this.sel; const here = this.section === 'work' && !!at && at.kind === 'session' && at.project === c.project && at.id === c.session;
    if (Date.now() - c.at > 60000 || !here) { this.wantConv = null; return; }
    if (!data.botsLoaded || !data.health || !data.ws || data.wsOffline) return;
    this.wantConv = null;
    if (data.infoOf(at) || !data.hasInbox()) return;
    const b = data.bots.find(x => x.workspace === c.project && liveIds(x).has(c.session));
    if (b) this.openBot(b.id, b.chat_session === c.session ? 'chat' : c.session);
  }
  resolveWant() {
    this.resolveConv();
    const w = this.wantItem; if (!w) return;
    if (Date.now() - w.at > 60000) { this.wantItem = null; return; }
    if (!data.botsLoaded) return;
    const s = data.infoOf({ project: w.project, kind: 'session', id: w.session }) as SessionInfo | null;
    const b = data.bots.find(x => x.workspace === w.project && liveIds(x).has(w.session)) ?? (s?.bot?.kind === 'chat' ? data.botOf(s) : null);
    if (!b) { this.wantItem = null; return; }
    const c = data.botItems[b.id];
    if (!c) { if (data.itemsTried(b.id)) this.wantItem = null; else data.wantBotItems(b.id); return; }
    this.wantItem = null;
    const it = c.supported ? [...c.items, ...c.closed].find(i => i.n === w.n) : null;
    if (it && (c.epoch ?? null) === w.epoch) this.openItem(b, it, c.epoch);
  }
  selectChat(id: string | null) { this.chatSel = id; this.chatSelection[this.chatEngine] = id; }
  setChatEngine(engine: 'simple' | 'advanced') { if (engine === this.chatEngine) return; this.chatSelection[this.chatEngine] = this.chatSel; this.chatEngine = engine; this.chatSel = this.chatSelection[engine]; }
  persist() {
    if (forgetting()) return;   // (the session ended: the page is leaving, ownerData.ts)
    try { localStorage.setItem('agents.ui', JSON.stringify({ view: this.view, canvasBy: this.canvasBy, sel: this.sel, cols: this.cols, closed: this.closed, cardTab: this.cardTab, cards: this.cards, groups: this.groups, settingsTab: this.settingsTab, routinesTab: this.routinesTab, chatSel: this.chatSel, chatEngine: this.chatEngine, chatSelection: this.chatSelection, sideTab: this.sideTab, botSel: this.botSel, botSub: this.botSub, roomSel: this.roomSel })); } catch {}
  }
  /** Open a bot in its section: its common chat, a conversation open next to it or one of its workers (the session's id); on the phone straight on the conversation
   *  screen. Its place in a room is opened as the room, and every way to a chat of a bot comes through here — a push, a request, a budget card, "opened from the
   *  chat …" */
  openBot(id: string, sub = 'chat') {
    const b = sub === 'chat' ? null : data.bot(id), room = b ? data.roomOf(b.workspace, sub) : null;
    if (b && room !== null) { this.goto({ project: b.workspace, kind: 'session', id: sub }); return; }
    this.roomSel = null; this.roomNew = null; this.section = 'routines'; this.botsTab = 'bots'; this.botSel = id; this.botSub = sub; this.botMain = 'chat'; this.botNew = null; this.popen = false; if (phone()) this.botView = 'chat';
  }
  /** Open a bot's item: its conversation in the section (one closed since — the common chat, where the platform moves it) and its
   *  card in "Work" — the panel beside the conversation where it stands, else the main area (a phone's too). `epoch` — of the
   *  copy the item was read from: the number means this item only within it. */
  openItem(b: Bot, it: { n: number; chat: string }, epoch: string | null) {
    this.openBot(b.id, it.chat !== b.chat_session && openIds(b).has(it.chat) ? it.chat : 'chat');
    this.botItem = { bot: b.id, n: it.n, epoch }; this.showBotView('work'); data.itemsReborn = null;
  }
  /** Canvas layout from the core; the server beats the local
   *  cache. */
  async loadLayout() {
    try {
      const l = await api.agentsLayoutGet();
      if (l && Array.isArray(l.cards)) { this.cards = (l.cards as Card[]).filter(plainRef).map(normCard); this.cols = (l.cols ?? 0) as 0 | 1 | 2 | 3; this.groups = ((l as any).groups ?? {}) as Record<string, string[]>; }
      this.lastSaved = this.layoutSnap();
    } catch {} finally { this.layoutLoaded = true; }
  }
  layoutSnap() { return JSON.stringify({ cards: this.cards, cols: this.cols, groups: this.groups }); }
  saveLayout() {
    const snap = this.layoutSnap(); if (!this.layoutLoaded || snap === this.lastSaved) return;
    clearTimeout(this.saveT); this.saveT = setTimeout(() => { this.lastSaved = snap; api.agentsLayoutPut(JSON.parse(snap)).catch(() => {}); }, 800);
  }
  onCanvas(r: Ref) { return this.cards.some(c => same(c, r)); }
  // (a bot's place in a room is no card of the canvas)
  addCard(r: Ref) { if (r.kind === 'session' && data.roomOf(r.project, r.id) !== null) return; if (!this.onCanvas(r)) this.cards = [...this.cards, { ...r, w: 1, h: H_DEF }]; this.focus(r); this.setFolded(r, false); }
  /** Collapsible cards: on the phone cards are collapsed by default and work as an accordion
   * (one expanded), the state is on the device (localStorage `agents.fold`); on desktop and tablet — expanded by default and
   * collapsed independently, a collapsed one takes one grid cell with its header; the state is separate (`agents.foldd`) so
   * the phone accordion does not collapse everything on the desktop. `isPhone` is reactive: on a window width change its own
   * set is taken. */
  /** The "Session name" dialog: which session is being renamed */
  rename = $state<Ref | null>(null);
  /** another engine for a bot, picked in its main chat, waits for the owner's yes (BotEngineAsk.svelte) */
  engineAsk = $state.raw<EngineAsk | null>(null);
  isPhone = $state(phone());
  /** a finger is the pointer (a phone, a tablet) */
  coarse = $state(typeof matchMedia === 'function' && matchMedia('(pointer: coarse)').matches);
  /** the phone's on-screen keyboard is open (`html.kbd`, App.svelte): parts that may fold, fold */
  kbd = $state(typeof document !== 'undefined' && document.documentElement.classList.contains('kbd'));
  /** Narrow screen (≤ 1099px): the sidebar slides over the conversation, the preview stays a tab of the session
   *  panel */
  isNarrow = $state(narrow());
  /** Sidebar on the right: tab and width; width 0 — the CSS default, changed only with the
   *  "wider/narrower" buttons */
  sideTab = $state<'inspector' | 'preview' | 'browser'>('inspector');
  sideW = $state<number>((() => { try { return Number(localStorage.getItem('agents.side') || 0) || 0; } catch { return 0; } })());
  /** Step of the sidebar width buttons; the limit is
   *  60% of the window */
  sideStep = 180;
  sideDefault(): number { return typeof matchMedia === 'function' && matchMedia('(min-width: 1400px)').matches ? 340 : 320; }
  sideWider() { const cur = this.sideW || this.sideDefault(); const max = Math.max(this.sideDefault(), Math.floor(window.innerWidth * 0.6)); this.setSideW(Math.min(max, cur + this.sideStep)); }
  sideNarrower() { const cur = this.sideW || this.sideDefault(); const next = cur - this.sideStep; this.setSideW(next <= this.sideDefault() ? 0 : next); }
  setSideW(w: number) { this.sideW = w; try { if (w) localStorage.setItem('agents.side', String(w)); else localStorage.removeItem('agents.side'); } catch {} }
  /** Open the workspace preview: on desktop — the sidebar on the "Preview" tab, on a narrow screen — a tab in the
   *  session panel */
  openPreview() { this.sideTab = 'preview'; this.inspector = true; }
  openAgentBrowser() { this.sideTab = 'browser'; this.inspector = true; }
  fold = $state<Record<string, boolean>>(JSON.parse((() => { try { return localStorage.getItem('agents.fold') ?? '{}'; } catch { return '{}'; } })()));
  foldD = $state<Record<string, boolean>>(JSON.parse((() => { try { return localStorage.getItem('agents.foldd') ?? '{}'; } catch { return '{}'; } })()));
  folded(r: Ref): boolean { return this.isPhone ? (this.fold[key(r)] ?? true) : (this.foldD[key(r)] ?? false); }
  setFolded(r: Ref, folded: boolean) {
    if (this.isPhone) {
      const next = { ...this.fold };
      if (!folded) { for (const c of this.cards) next[key(c)] = true; }
      next[key(r)] = folded; this.fold = next;
      try { localStorage.setItem('agents.fold', JSON.stringify(next)); } catch {}
    } else {
      const next = { ...this.foldD, [key(r)]: folded }; this.foldD = next;
      try { localStorage.setItem('agents.foldd', JSON.stringify(next)); } catch {}
    }
  }
  toggleFold(r: Ref) { this.setFolded(r, !this.folded(r)); }
  focus(r: Ref) {
    this.flash = key(r);
    setTimeout(() => document.querySelector(`[data-card="${CSS.escape(key(r))}"]`)?.scrollIntoView({ block: 'nearest', behavior: 'smooth' }), 60);
    setTimeout(() => { if (this.flash === key(r)) this.flash = ''; }, 1600);
  }
  removeCard(r: Ref) { this.cards = this.cards.filter(c => !same(c, r)); }
  // (a book: the inspector open is the right page; a conversation chosen in the list on the left page is shown there, the inspector
  // shuts)
  open(r: Ref) { this.sel = r; this.popen = false; if (fold.span === 'book') this.inspector = false; if (this.section !== 'work') this.section = 'work'; if (phone()) this.view = 'thread'; if (this.view === 'code') this.addCard(r); }
  goto(r: Ref) { if (this.toRoom(r)) return; this.section = 'work'; this.view = 'thread'; this.sel = r; this.popen = false; }
  expand(r: Ref) { this.sel = r; this.view = 'thread'; }
  openMcp(project: string) { this.mcpWs = project; this.settingsTab = 'mcp'; this.section = 'settings'; this.popen = false; }
  toCanvas(r: Ref) { this.view = 'code'; this.addCard(r); }
  /** Card size in columns and rows; values are clamped to the allowed range */
  resize(r: Ref, w?: number, h?: number) { this.cards = this.cards.map(c => (same(c, r) ? normCard({ ...c, w: w ?? c.w, h: h ?? c.h }) : c)); }
  reorder(srcKey: string, beforeKey: string | null) {
    const src = this.cards.find(c => key(c) === srcKey); if (!src) return;
    const rest = this.cards.filter(c => key(c) !== srcKey); const at = beforeKey ? rest.findIndex(c => key(c) === beforeKey) : -1;
    if (at < 0) rest.push(src); else rest.splice(at, 0, src); this.cards = rest;
  }
  /** Cards of vanished sessions are removed by themselves (an unreachable agentd is not a reason). So
   *  is one of a bot's place in a room: it is in no list of the owner's. */
  prune() {
    const next = this.cards.filter(c => { const p = data.project(c.project); return (!p || !p.reachable || data.infoOf(c)) && !(c.kind === 'session' && data.roomOf(c.project, c.id) !== null); });
    if (next.length !== this.cards.length) this.cards = next;
  }
}
export const ui = new Ui();

// ---------- actions on sessions ----------
/** Engines: labels and icons without a request to the workspace (the agentd
 *  catalog is the same). A retired engine (adapters.ts `RETIRED_ENGINES`) keeps its title and icon for its old
 *  conversations. */
export const ENGINES: { id: string; title: string; icon: string }[] = [{ id: 'claude', title: 'Claude Code', icon: 'claude' }, { id: 'codex', title: 'Codex', icon: 'codex' }, { id: 'pi', title: 'pi', icon: 'pi' }, { id: 'antigravity', title: 'Antigravity', icon: 'antigravity' }, { id: 'omp', title: 'Oh My Pi', icon: 'omp' }, { id: 'dsh', title: 'DeepSeek Harness', icon: 'dsh' }];
export const engineTitle = (id?: string | null) => ENGINES.find(e => e.id === id)?.title ?? retiredOf(id) ?? (id === 'claude' ? 'Claude' : id ?? '');
export const engineIcon = (id?: string | null) => ENGINES.find(e => e.id === id)?.icon ?? RETIRED_ENGINES.find(e => e.id === id)?.icon ?? 'cpu';
/** Can the conversation be started again (resumed, forked, given an account): not one of a retired engine. */
export const runnable = (i: SessionInfo | PtyInfo | null | undefined) => !retiredOf((i as SessionInfo | null | undefined)?.agent);
const TUI_BIN: Record<string, string> = { claude: 'claude', codex: 'codex', pi: 'pi', antigravity: 'agy', omp: 'omp' };
/** Has the engine a terminal interface of its own: DeepSeek Harness has none — no "TUI" item in the "+" menu, no CLI tab of
 *  its conversation. An engine not listed here (a retired one) is asked nothing. */
export const hasTui = (id?: string | null) => !!TUI_BIN[id ?? 'claude'];
/** An engine that takes a picture only by its own word (agentd acp.rs `images_taken`): until the adapter has told what the
 *  conversation's engine said, such a conversation is offered no clip — it must not show and go. */
export const picturesByWord = (id?: string | null) => id === 'dsh';
/** The engine a setting was shown for, said with it: a chat may have changed its engine meanwhile and refuses what was meant for the other. An adapter from before is told nothing */
const shownOn = (r: Ref) => (keepsTalk(data.project(r.project)) ? (data.infoOf(r) as SessionInfo | null)?.agent : undefined);

export const actions = {
  async createSession(project: string, agent: string) {
    try {
      const st = await agents.settings().catch(() => null);
      const mode = (st as any)?.defaults?.[`perm_${agent}`] || undefined;
      const model = (st as any)?.defaults?.[agent] || undefined;
      const cache_ttl = agent === 'claude' ? ((st as any)?.defaults?.cache_claude || undefined) : undefined;
      const s = await api.sessionCreate(project, { agent, title: agent === 'codex' ? 'Codex' : agent === 'claude' ? 'Claude' : engineTitle(agent), permission_mode: mode, model, cache_ttl: cache_ttl === 'auto' ? undefined : cache_ttl });
      await data.loadWs(); ui.open({ project, kind: 'session', id: s.id }); toast(t('toast.created', { ws: project }));
    } catch (e) { toast(msg(e), 'bad'); }
  },
  /** Engine install — in a terminal (npm install -g), the card opens right away; then the engine catalog is polled every
   * 15 s until the engine shows up as installed (agentd re-reads it by the stamp the install command sets) — then a
   * toast, and the "+" menu has "Chat with …". One re-read after 90 s was not enough: the install takes longer, and the
   * agentd cache managed to fill with the "not installed" state. */
  async installEngine(project: string, id: string) {
    try {
      const p = await api.engineInstall(project, id);
      await data.loadWs(); ui.open({ project, kind: 'pty', id: p.id }); toast(t('toast.engineInstall', { name: engineTitle(id) }), 'info');
      const started = Date.now();
      const tick = async () => {
        if (Date.now() - started > 20 * 60000) return;
        const list = await data.loadEngines(project, true);
        if (list.find(e => e.id === id)?.installed) { toast(t('toast.engineInstalled', { name: engineTitle(id) }), 'ok'); return; }
        setTimeout(tick, 15000);
      };
      setTimeout(tick, 15000);
    } catch (e) { toast(msg(e), 'bad'); }
  },
  async createPty(project: string, kind: string) {
    try {
      const p = await api.ptyCreate(project, { cmd: kind === 'shell' ? undefined : ['bash', '-lic', `exec ${TUI_BIN[kind] ?? kind}`], title: kind === 'shell' ? t('agents.newShell') : engineTitle(kind), engine: kind === 'shell' ? undefined : kind });
      await data.loadWs(); ui.open({ project, kind: 'pty', id: p.id }); toast(t('toast.shellCreated', { ws: project }));
    } catch (e) { toast(msg(e), 'bad'); }
  },
  /** Stop a live session; remove a finished one entirely (the journal is
   *  deleted). */
  /** Delete a conversation in one action, for a live session too: stop (or detach the CLI), wait and remove — with a
   *  confirmation.
   * The owner could not find deletion for Antigravity: a live session and a session with an open TUI had only "stop"/"detach CLI" in the
   * menu. */
  async deleteSession(r: Ref) {
    const info = data.infoOf(r); if (!info) return;
    if (!window.confirm(t('sess.deleteConfirm', { title: titleOf(r) }))) return;
    try {
      for (let i = 0; i < 4 && data.infoOf(r); i++) {
        if (r.kind === 'pty') await api.ptyKill(r.project, r.id); else await api.sessionDelete(r.project, r.id);
        for (let w = 0; w < 20; w++) { await data.loadWs(); const cur = data.infoOf(r); if (!cur || !live(cur)) break; await new Promise(res => setTimeout(res, 400)); }
      }
      if (!data.infoOf(r)) { ui.removeCard(r); if (ui.sel && same(ui.sel, r)) ui.sel = null; toast(t('toast.removed'), 'info'); }
      else toast(t('toast.stopped'), 'info');
    } catch (e) { toast(msg(e), 'bad'); }
  },
  async stopOrRemove(r: Ref) {
    const info = data.infoOf(r); if (!info) return;
    try {
      if (!live(info)) { if (!window.confirm(t('sess.deleteConfirm', { title: titleOf(r) }))) return; }
      if (r.kind === 'pty') await api.ptyKill(r.project, r.id); else await api.sessionDelete(r.project, r.id, live(info));
      await data.loadWs();
      // a bot's conversation asleep: its first DELETE only takes the mark off — 202, the conversation stays, stopped as it
      // was. The owner asked to remove it and agreed: the second removes it (`deleteSession` repeats as well)
      const now = data.infoOf(r);
      if (r.kind === 'session' && asleep(info) && now && !live(now)) { await api.sessionDelete(r.project, r.id); await data.loadWs(); }
      if (!data.infoOf(r)) { ui.removeCard(r); if (ui.sel && same(ui.sel, r)) ui.sel = null; toast(t('toast.removed'), 'info'); } else toast((info as SessionInfo).tui && !info.alive ? t('toast.cliOff') : t('toast.stopped'), 'info');
    } catch (e) { toast(msg(e), 'bad'); }
  },
  /** Conversation fork: a new session with a copy of the history (up to event at_seq or whole), opens
   *  next to it. */
  async fork(r: Ref, at_seq?: number) {
    try { const ns = await api.sessionFork(r.project, r.id, at_seq != null ? { at_seq } : {}); await data.loadWs(); toast(t('toast.forked', { title: ns.title })); ui.open({ project: r.project, kind: 'session', id: ns.id }); } catch (e) { toast(msg(e), 'bad'); }
  },
  async resume(r: Ref) { try { await api.sessionCreate(r.project, { resume: r.id }); await data.loadWs(); toast(t('toast.resumed')); } catch (e) { toast(msg(e), 'bad'); } },
  /** Start a stopped workspace — the core's own call, as the card of a project in the Desktop makes it (`wsStart`): a bot's
   *  question waits for it. Its button is off while the call is on its way; the tree is read after it. */
  async startWorkspace(project: string) {
    if (data.startingOf(project)) return;
    const at = Date.now(); data.starting = { ...data.starting, [project]: at };
    // the start stands until the tree says the workspace runs or failed, or the limit is over
    const drop = () => { if (data.starting[project] === at) { const { [project]: _, ...rest } = data.starting; data.starting = rest; } };
    try { const v = await api.wsStart(project); toast(t(v?.workspace?.status === 'running' ? 'ask.wsStarted' : 'ask.wsStarting', { ws: project })); setTimeout(drop, START_LIMIT); await data.loadWs(); }
    catch (e) { drop(); toast(msg(e), 'bad'); }
  },
  /** Dev server preview: the "⋯" menu item — the same per-workspace setting as in Settings → Browser; turning it off removes the routes */
  async togglePreview(project: string) {
    const on = !data.browserOf(project).preview;
    try {
      await data.setBrowser(project, { preview: on });
      if (!on) { const prev = await api.previews(project).catch(() => ({ previews: [] as { port: number }[] })); for (const r of prev.previews) await api.previewRemove(project, r.port).catch(() => {}); if (ui.sideTab === 'preview') ui.sideTab = 'inspector'; }
      else if (!ui.isNarrow && ui.sel?.project === project) ui.openPreview();
      toast(t(on ? 'browser.enabledToast' : 'browser.disabledToast', { project }));
    } catch (e) { toast(msg(e), 'bad'); }
  },
  /** Agent browser: enable — Chromium and the MCP server in the workspace, the "Browser" tab in the sidebar; disable — remove both */
  async toggleAgentBrowser(project: string) {
    const on = !data.browserOf(project).agent;
    try {
      if (on) { const st = await api.browserSet(project, true); if (!st.installed) { toast(t('abrowser.notInstalled'), 'bad'); } }
      else await api.browserSet(project, false).catch(() => {});
      await data.setBrowser(project, { agent: on });
      if (on && ui.sel?.project === project) ui.openAgentBrowser(); else if (!on && ui.sideTab === 'browser') ui.sideTab = 'inspector';
      toast(t(on ? 'abrowser.enabledToast' : 'abrowser.disabledToast', { project }));
    } catch (e) { toast(msg(e), 'bad'); }
  },
  /** Own name: the dialog and saving; an empty string brings back the auto-title */
  rename(r: Ref) { ui.rename = r; },
  async setLabel(r: Ref, label: string) { try { await api.sessionLabel(r.project, r.id, label); await data.loadWs(); toast(t('toast.renamed')); } catch (e) { toast(msg(e), 'bad'); throw e; } },
  async setModel(r: Ref, model: string | null) { try { await api.sessionModel(r.project, r.id, model, null, shownOn(r)); await data.loadWs(); } catch (e) { toast(msg(e), 'bad'); } },
  async setMode(r: Ref, mode: string) { try { await api.sessionMode(r.project, r.id, mode, shownOn(r)); await data.loadWs(); } catch (e) { toast(msg(e), 'bad'); } },
  /** Reassign the account: the core restarts the session process with the same history (for a finished one — simply starts it
   *  again). */
  async setAccount(r: Ref, account: string | null) { try { await api.sessionAccount(r.project, r.id, account); await data.loadWs(); toast(t(keepsTalk(data.project(r.project)) ? 'acc.toast' : 'toast.account', { label: account ? (data.accounts.find(a => a.id === account)?.label ?? account) : t('set.gate') })); } catch (e) { toast(msg(e), 'bad'); } },
  /** Answer a request of an agent; tells whether it went — what a voice command says after it is true only then */
  async permission(project: string, id: string, body: { request_id: string; behavior: 'allow' | 'deny'; answers?: unknown; remember?: boolean; message?: string; scope?: 'session' | 'project' | 'user' }): Promise<boolean> {
    try { await api.sessionPermission(project, id, body); toast(body.behavior === 'allow' ? (body.answers ? t('toast.answered') : t('toast.allowed')) : t('toast.denied'), body.behavior === 'allow' ? 'ok' : 'bad'); await data.loadInbox(); await data.loadWs(); return true; } catch (e) { toast(msg(e), 'bad'); return false; }
  },
  ide(project: string) { const a = data.project(project)?.apps.find(a => a.slug === 'code-server'); if (a) window.open(a.url, '_blank', 'noopener'); },
};

// ---------- labels ----------
/** The account a run of this engine gets in the workspace when its agent names none (the core's choice, `data.accountsAuto`);
 *  null — it goes through the project gate. */
export const autoAccount = (agent?: string | null, workspace?: string | null): Account | null => { const id = data.accountsAuto[agent ?? '']?.[workspace ?? '']; return (id && data.accounts.find(a => a.id === id)) || null; };
/** Accounts of the session provider: for Claude — claude/anthropic, for Codex —
 *  codex/openai, for Antigravity — its Google accounts; none for pi, Oh My Pi and a retired engine. */
export const accountsFor = (agent?: string | null) => data.accounts.filter(a => (agent === 'codex' ? ['codex', 'openai'].includes(a.provider) : agent === 'antigravity' ? a.provider === 'antigravity' : agent === 'dsh' ? a.provider === 'deepseek' : agent === 'pi' || agent === 'omp' || retiredOf(agent) ? false : ['claude', 'anthropic'].includes(a.provider)));
/** The "Account" section for the session menu (card, tree, Thread, chat): the project gate and the provider accounts, the
 *  current one marked. */
export function accountMenu(r: Ref): MenuItem[] {
  const s = data.infoOf(r) as SessionInfo | null; if (!s || r.kind !== 'session' || !runnable(s)) return [];
  return [
    // (the talk goes along to another account — Antigravity's lives in the home of its account, pi and Oh My Pi begin theirs anew at every start: there it goes on
    // by a retelling —, and the turn that runs is cut: the core stops the process. An agent of the workspace from before restarts the chat, as it did)
    { sep: true }, { header: true, label: !keepsTalk(data.project(r.project)) ? t('sess.menu.accountHdr') : t(['antigravity', 'pi', 'omp'].includes(s.agent) ? 'acc.menuRecap' : 'acc.menu') + (s.alive && (s.status === 'working' || s.status === 'waiting') ? ` · ${t('acc.menuCut')}` : '') },
    { icon: 'globe', label: t('set.gate'), checked: !s.account, on: () => actions.setAccount(r, null) },
    ...accountsFor(s.agent).map(a => ({ avatar: engineIcon(s.agent), label: a.label, hint: a.kind === 'subscription' ? t('set.kindSubscription') : a.kind === 'proxy' ? t('set.kindProxy') : t('set.kindKey'), checked: s.account === a.id, on: () => actions.setAccount(r, a.id) })),
  ];
}
export const agentName = (a: string) => (a === 'claude' ? 'Claude' : a === 'codex' ? 'Codex' : ENGINES.some(e => e.id === a) || retiredOf(a) ? engineTitle(a) : t('agents.newShell').toLowerCase());
export const shortModel = (m?: string | null) => (m || '').replace('claude-', '').replace('-medium', '');
export const modeLabel = (m?: string | null) => ({ default: t('agents.modeDefault'), acceptEdits: t('agents.modeAcceptEdits'), plan: t('agents.modePlan'), bypassPermissions: t('agents.modeBypass'), 'on-request': t('agents.modeOnRequest'), untrusted: t('agents.modeUntrusted'), never: t('agents.modeNever'), auto_edit: t('acpmode.auto_edit'), autoEdit: t('acpmode.auto_edit'), yolo: t('acpmode.yolo') } as Record<string, string>)[m || 'default'] || m || '';
/** The built-in lists (the flagships) — what the forms offer until the proxy's catalog is read and where a gate lists
 *  nothing. The lists themselves come from the catalog: `modelsFor`. */
export const MODELS_FOR: Record<string, string[]> = { claude: ['claude-fable-5-2', 'claude-opus-5-5', 'claude-sonnet-5-5', 'claude-haiku-5-5'], codex: ['gpt-6.2-astra', 'gpt-6.2-sol', 'gpt-6.1-sol', 'gpt-6-astra', 'gpt-5.6-terra'], pi: ['agentverse-gate/claude-sonnet-5-5', 'agentverse-gate/claude-opus-5-5', 'agentverse-gate/gpt-6.2-astra'], antigravity: [], omp: [], dsh: [] };
/** The models an engine can be given where there is no conversation to ask (the card of an agent or a bot, the default
 *  models): the chat models of the engine's channel in the proxy's catalog of the workspace ('' — of every gate), the newest
 *  family first — what the proxy serves today, not a list written into the app. pi takes any chat model of the gate under its
 *  provider prefix. The catalog is read by the caller (`data.loadGateCatalog`); until then, and for a gate that lists
 *  nothing, the built-in list. `keep` — the values that must stay in the list whatever the catalog says: the one saved
 *  earlier (it is not lost by picking another before the form is saved) and the one chosen now. */
export function modelsFor(engine?: string | null, workspace?: string | null, ...keep: (string | null | undefined)[]): string[] {
  const e = engine ?? 'claude';
  const chat = (data.gateCatalog[workspace ?? ''] ?? []).filter(m => (m.kind ?? 'chat') === 'chat');
  const newest = (l: GateModel[]) => [...l].sort((a, b) => familyRank(b.family) - familyRank(a.family) || (a.family ?? '').localeCompare(b.family ?? '') || a.id.localeCompare(b.id, undefined, { numeric: true }));
  let ids: string[] = [];
  if (e === 'claude' || e === 'codex') ids = newest(chat.filter(m => m.provider === e)).map(m => m.id);
  // (DeepSeek Harness through the gate names a model as pi does; its own models by a key are listed by its conversation)
  else if (e === 'pi' || e === 'dsh') ids = byProvider(chat).flatMap(g => g.models.map(m => `agentverse-gate/${m.id}`));
  ids = [...new Set(ids)];
  if (!ids.length) ids = MODELS_FOR[e] ?? [];
  const kept = [...new Set(keep.filter((k): k is string => !!k && !ids.includes(k)))];
  return kept.length ? [...kept, ...ids] : ids;
}
export const MODES_FOR: Record<string, string[]> = { claude: ['default', 'acceptEdits', 'plan', 'bypassPermissions'], codex: ['on-request', 'untrusted', 'never'], pi: [], antigravity: ['default', 'acceptEdits', 'plan', 'auto'], omp: ['default', 'plan'], dsh: ['default', 'bypassPermissions'] };
export function titleOf(r: Ref): string { const i = data.infoOf(r); return !i ? '…' : r.kind === 'pty' ? ((i as PtyInfo).title || (i as PtyInfo).cmd.join(' ')) : ((i as SessionInfo).label || (i as SessionInfo).title); }
/** Session auto-title (the first message / the provider journal) — shown in tooltips when the owner gave their own name */
export function autoTitleOf(r: Ref): string { const i = data.infoOf(r); return !i ? '' : r.kind === 'pty' ? ((i as PtyInfo).title || (i as PtyInfo).cmd.join(' ')) : (i as SessionInfo).title; }
export function agentOf(r: Ref): string { return r.kind === 'pty' ? 'shell' : ((data.infoOf(r) as SessionInfo | null)?.agent ?? 'claude'); }
/** Live: the headless process is running or the native TUI is attached (terminal
 *  mode). */
export const live = (i: SessionInfo | PtyInfo | null | undefined) => !!i && (i.alive || !!(i as SessionInfo).tui);
/** A bot's conversation asleep: canvasBoards.ts, where the state of a card is read for its dot and for "By status" */
export { asleep, cutOff };
/** Stop button label: for a TUI — "detach CLI", for a process — "stop", for a finished one — "remove". */
export const stopLabel = (i: SessionInfo | PtyInfo | null | undefined, menu = false) => !live(i) ? (menu ? t('sess.menu.delete') : t('insp.remove')) : (i as SessionInfo).tui && !i!.alive ? (menu ? t('sess.menu.detach') : t('thread.detach')) : menu ? t('sess.menu.stop') : t('thread.stop');
/** The dot of a card or a row of the tree: what its conversation or terminal is doing — the reading "By status" groups the canvas by
 *  (canvasBoards.ts `phaseOf`) */
export function dotOf(r: Ref): string { return DOT[phaseOf(r.kind, data.infoOf(r))]; }
export function statusText(s: SessionInfo): string {
  if (s.tui && !s.alive) return t('st.tui');
  // a conversation asleep is the bot's free one: the list of the bot says the same word
  if (asleep(s)) return t('bots.th.st.idle');
  if (cutOff(s)) return t('turn.failed');
  if (s.alive && s.status === 'idle' && s.background) return t('st.background', { n: s.background });
  return s.status === 'working' ? t('st.working') : s.status === 'waiting' ? t('st.waiting') : s.status === 'error' ? t('st.failed') : !s.alive || s.status === 'exited' ? t('st.exited') : s.status === 'starting' ? t('st.starting') : t('st.idle');
}
/** A bot's state in one line: "waiting for you · 1", "working · 2", "quiet · 5 h", "the workspace is stopped" — and what of the host's inbox
 *  waits or did not go, after it: "… · queued 2 · not delivered 1" */
export function botStateText(st: BotStatus): string {
  const s = botStateCore(st); const ib = countsWords(st.inbox);
  return ib ? `${s} · ${ib}` : s;
}
function botStateCore(st: BotStatus): string {
  // the owner's pause first: "paused since 14:05", "everything stopped at 14:05 — paused" — with what else is said after it (a quiet bot
  // is said by its pause alone) (the workspace's agent cannot pause a bot: "the pause does not hold", not "paused since …")
  if (st.paused) { const p = st.paused.holds === false ? t('pz.line.unheld') : pauseWords(st.paused, true); return st.kind === 'quiet' ? p : `${p} · ${botStateCore({ ...st, paused: null })}`; }
  // …then the core's spending stop: "spending limit used up" — no message is taken either; "the spending limit holds" — the margin of its lifting
  if (st.spend) { const s = t(exhausted(st.spend) ? 'hl.line.out' : 'hl.line.held'); return st.kind === 'quiet' ? s : `${s} · ${botStateCore({ ...st, spend: null })}`; }
  // a question of a stopped workspace's bot waits all the same; a workspace starting says so
  if (st.kind === 'stopped' && st.starting) return st.waiting ? t('ask.botStarting', { n: st.waiting }) : t('ask.wsStartingState');
  if (st.kind === 'stopped') return st.waiting ? t('ask.botStopped', { n: st.waiting }) : t('bots.st.stopped');
  if (st.kind === 'waiting') return t('bots.st.waiting', { n: st.waiting });
  if (st.kind === 'working') return t('bots.st.working', { n: st.working });
  return st.since ? t('bots.st.quietFor', { when: fmt.ago(st.since) }) : t('bots.st.quiet');
}
/** A sum of dollars in the app's language — "$1,84" in Russian, "$1.84" in English —, and one under a cent "<$0,01", not
 *  "$0,00": every sum of the app in one format, those of one panel too */
/** How often a panel that needs a workspace's catalog of engines asks for it while it is open (ms): a read that failed is
 *  asked again at most this often, one that came is kept 5 minutes (`loadEngines`) */
export const ENGINES_RETRY_MS = 60_000;
/** Where a bot's workers stand is read again when they change, not oftener than this; a read that failed — after
 * `PROGRESS_RETRY_MS` */
export const PROGRESS_GAP_MS = 6000;
/** How long a worker at work may write on with no frame of its progress from the hub before the context is read for it once (the
 * service sends a frame at most once in 3 s a workspace; a frame may be lost, a core of before passes none) */
export const PROGRESS_SILENCE_MS = 10000;
const PROGRESS_RETRY_MS = 30_000;
/** The Git panel's list of a repository's worktrees is kept this long (the panel itself reads it every 15 s) when the record of
 *  a worker shown in one of its copies changes; with none changing, the list is read again after `WORKTREES_IDLE_MS` */
export const WORKTREES_FRESH_MS = 15_000;
/** A bot's copies by the adapter's look are not read oftener: the adapter keeps its answer ten seconds while nothing changes */
export const COPIES_FRESH_MS = 10_000;
/** …and while a worker at work in a copy shown only writes in its turn (no change of its state or directory), not oftener than this */
export const COPIES_BUSY_MS = 60_000;
/** The route of a bot's copies that answered 502 is asked again not oftener */
export const COPIES_NO_ROUTE_MS = 300_000;
const WORKTREES_IDLE_MS = 60_000;
export const money = (n?: number | null): string => {
  const v = n ?? 0; const f = (x: number) => `$${x.toLocaleString(locale(), { minimumFractionDigits: 2, maximumFractionDigits: 2 })}`;
  return v > 0 && v < 0.01 ? `<${f(0.01)}` : f(v);
};
/** What a conversation cost: what its engine named (`usage.cost_usd`) and what the adapter estimated by the bot's table of
 *  prices where the engine named none — a bot's conversation on Codex, pi, Oh My Pi, Antigravity (`usage.cost_est_usd`) —,
 *  each within what can be true (bounds.ts); `est` — the estimate in it, `named` — the rest. A conversation with no estimate
 *  is the sum it always was */
export function costOf(u: SessionUsage | null | undefined): { usd: number; est: number; named: number } {
  const est = bounded(u?.cost_est_usd, 'usd') ?? 0;
  if (!(est > 0)) return { usd: u?.cost_usd ?? 0, est: 0, named: u?.cost_usd ?? 0 };
  const named = bounded(u?.cost_usd, 'usd') ?? 0;
  return { usd: named + est, est, named };
}
/** The sum of a conversation: "≈ $1,84" when an estimate is in it, else "$0,42", as always */
export function costText(u: SessionUsage | null | undefined): string { const c = costOf(u); return c.est > 0 ? t('wk.cost.approx', { sum: money(c.usd) }) : money(c.usd); }
/** What of the sum is an estimate, in words: "estimated from tokens" (all of it), "of it $0.30 — estimated from tokens";
'' — nothing */
export function costNote(u: SessionUsage | null | undefined): string { const c = costOf(u); return !(c.est > 0) ? '' : c.named > 0 ? t('bp.now.est', { est: money(c.est) }) : t('wk.cost.estAll'); }
/** …and the conversation's turns left without a price (`unpriced_turns`, in no sum): "estimated from tokens · + 2 turns
 *  without a price", for a hover over a sum or a line of its own; '' — nothing to say */
export function costHint(s: SessionInfo | null | undefined): string { const np = unpricedOf(s); return [costNote(s?.usage), np ? tn('wk.unpriced', np) : ''].filter(Boolean).join(' · '); }
/** Date and time in the language locale: today — time only, otherwise day and
 *  month. */
export function when(ts?: number | null): string {
  if (!ts) return ''; const d = new Date(ts * 1000); const now = new Date();
  const hm = fmt.time(d);
  return d.toDateString() === now.toDateString() ? hm : `${fmt.date(d, { day: 'numeric', month: 'short' })} ${hm}`;
}
/** A moment said in words of the language, with its own preposition: today — the dictionary's `key` with the time ("at
 *  15:40"), another day — its `<key>Day` with the date and the time in their own places ("18 Dec at 15:40", "el 18 dic a las
 *  15:40"): a date is not put where a time stands; `params` — the key's other places */
export function whenWords(key: string, ts: number, params?: Record<string, unknown>): string {
  const d = new Date(ts * 1000); const time = fmt.time(d);
  return d.toDateString() === new Date().toDateString() ? t(key, { ...params, at: time }) : t(`${key}Day`, { ...params, date: fmt.date(d, { day: 'numeric', month: 'short' }), time });
}
export const runIcon = (st: string) => (st === 'done' ? 'check' : st === 'running' ? 'play' : st === 'skipped' ? 'more' : 'alert');
export const runClass = (st: string) => (st === 'done' ? 'ok' : st === 'running' ? 'working' : st === 'skipped' ? '' : 'failed');
export const fmtK = (n?: number | null) => (n == null ? '—' : n >= 1e6 ? (n / 1e6).toFixed(1) + 'M' : n >= 1000 ? (n / 1000).toFixed(1) + 'k' : String(n));
export const ago = (ts?: number | null) => fmt.ago(ts);
