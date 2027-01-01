// The bot calls the owner (`notify_owner`) while the app is open on another screen — the push of the call is not shown while a window of the app is seen.
// The service tells the app of no outcome of a request: its hub has no event of it (`bots`, `bot_jobs`, `bot_items`, `bot_inbox` and the frames of the
// tree only). So the app reads the conversation again — its journal past what it read last — when the hub's tree says it moved (`last_seq` of the
// conversation's record); no timer of its own, at most one read a conversation in `GAP_MS`. A line `system/bot_request` there with the outcome `done` of a
// request `notify` (not one the host is unsure of) is a call: a notification in the app (a toast with "Open") and a mark until the conversation is opened.
// Only with a service that names `bot_requests` and an adapter of the workspace that knows them, for the bots' living conversations and while the tab is
// seen (a hidden one gets the push); a conversation on the screen calls no one — its feed has the line. The app's own start reads nothing: what came
// before it is no call. A call is not lost. Its mark lives until its conversation is opened — kept in the tab's session storage, a reload keeps it — and
// is seen where the owner meets it: the conversation's line under the bot, the bot's line in the list of bots and in the tree of workspaces (a bell and
// the number of calls), "Bots" of the rail and of a phone's tab bar (the number); its toast stays until the owner closes it, presses "Open" or opens the
// conversation. The service worker hands every window the pushes (sw-extra.js `handlePush`): the push of a call (`bot_notify`) marks it too — while the
// tab is hidden as well. …and with the bot's calls off, while "Work" shows the bot, its conversations are read so all the same — for its ledger alone (a
// request refused in another conversation of the bot changes nothing the hub tells): no call told, no mark. A service that names `bot_request_events`
// tells the apps of every row of a bot's ledger that appeared or changed
// — the hub's `{kind: 'bot_request', bot, request}`, the row as `GET …/requests` gives it. Then no journal is read here, for a call or for a ledger: a
// call is the row of a request `notify` decided `done` (not `interrupted`) of a conversation of the bot, told and marked as one read used to be — the same
// key (bot + epoch + number) as the push's and the journal's, one toast a call; the ledgers go by the event (state.svelte.ts). A hidden tab marks it too,
// and adds its toast — it waits there — unless the call went by push (`via`): the device showed that one. A service without them — as before. What the
// hub's frames missed is read back. The socket came back (`hub_open`), or the hub sent its tree in place of the frames this app fell behind on
// (`workspaces` with `lagged: true`): `GET /bots/requests ?since=<cursor>` gives the rows of all the bots' ledgers that changed since, each heard as a
// frame is (`row` — the same key: nothing told twice). The cursor is the service's time — the latest `decided_at`/`acted_at` heard, by frame or read back;
// none heard yet — the `now` of the first read, made once the hub is live (its rows tell nothing: what came before the app's start is no call); never the
// browser's clock. One read at a time. …and the calls told are kept in the tab over a reload — a day, the last 200: a push or a frame of one coming late
// tells nothing; a call looked at in one tab of "Agents" goes from the others — its marks and its toast (a channel of the browser, or the `storage` event
// without one).
import { untrack } from 'svelte';
import { forgetting } from './ownerData';
import { api, agents, plainId, type Bot, type SessionEvent } from './api';
import { data, ui, hubTaps } from './state.svelte';
import { liveIds } from './botThreads';
import { adapterOf } from './botAdapter';
import { lineText } from './botItems';
import { switchesOf } from './botRequests';
import { toast, toasts } from './toast.svelte';
import { t } from './i18n';

/** how soon after the tree said a conversation moved it is read, and at most how often */
const GAP_MS = 1500;
/** how much of a journal one read takes at most (a conversation that moved by more is read from its last part) */
const TAIL = 400;
/** where the calls not looked at yet are kept: the tab's session storage — a reload keeps them, another tab starts without */
const STORE = 'agents.calls';
/** at most so many kept — the oldest go first */
const KEEP = 50;
/** A read back starts this much before the cursor — two rows told in the same moment may come in another order; what comes again tells nothing */
const SLACK_MS = 2000;
/** The first read (the service's `now`) failed — not again sooner than this */
const PRIME_GAP_MS = 30_000;
/** where the calls told are kept: `bot:epoch:number` → when (the browser's clock, only to forget them after a day), the tab's session storage — a
 *  reload keeps them, so a push or a frame of a call told already (looked at, or of the conversation then on the screen) coming late tells nothing */
const TOLD_STORE = 'agents.calls.told';
/** at most so many calls told kept — the oldest go first; none older than a day */
const TOLD_KEEP = 200;
const TOLD_DAY = 86_400_000;
/** the calls looked at in a tab, said to the other tabs of "Agents": a channel of the browser; without one — a key of the local storage, whose
 *  change the other tabs hear (`storage`) */
const BUS = 'agents.calls';
const SEEN_KEY = 'agents.calls.seen';
/** The room is what stands on the screen: the one open in the section of bots — the form of a new one may stand over it, on a phone the list */
export function roomSeen(room: string | null): boolean {
  return !!room && ui.section === 'routines' && ui.botsTab === 'bots' && ui.roomSel === room && !ui.roomNew && (!ui.isPhone || ui.botView === 'chat');
}
/** The conversation is on the owner's screen: the tab is seen and it is the conversation shown — in the section of bots (its bot and its
 *  line, no view of the bot over it), or in "Workspaces"; of a bot's place in a room — the room is */
export function onScreen(b: Bot, conv: string): boolean {
  if (typeof document !== 'undefined' && document.visibilityState !== 'visible') return false;
  if (roomSeen(data.roomOf(b.workspace, conv))) return true;
  if (ui.section === 'routines' && ui.botsTab === 'bots' && ui.botSel === b.id && !ui.roomOn && !ui.botNew && ui.botMain === 'chat') {
    const sub = ui.botSub === 'chat' ? b.chat_session : ui.botSub;
    if (sub === conv) return true;
  }
  return ui.section === 'work' && ui.sel?.kind === 'session' && ui.sel.project === b.workspace && ui.sel.id === conv;
}
/** A call the owner has not looked at yet: whose, from which conversation, its words, when */
export type CallMark = { bot: string; ws: string; conv: string; text: string; at: number };
function kept(): Record<string, CallMark> {
  const out: Record<string, CallMark> = {};
  try {
    const v = JSON.parse((typeof sessionStorage !== 'undefined' && sessionStorage.getItem(STORE)) || '{}') as Record<string, Partial<CallMark>> | null;
    for (const [k, m] of Object.entries(v && typeof v === 'object' ? v : {})) {
      if (m && typeof m.bot === 'string' && typeof m.ws === 'string' && typeof m.conv === 'string') out[k] = { bot: m.bot, ws: m.ws, conv: m.conv, text: typeof m.text === 'string' ? m.text : '', at: typeof m.at === 'number' ? m.at : 0 };
    }
  } catch { /* nothing kept */ }
  return out;
}
function keptTold(): Map<string, number> {
  const out = new Map<string, number>();
  try {
    const v = JSON.parse((typeof sessionStorage !== 'undefined' && sessionStorage.getItem(TOLD_STORE)) || '{}') as Record<string, unknown> | null; const now = Date.now();
    const list = Object.entries(v && typeof v === 'object' && !Array.isArray(v) ? v : {}).filter((e): e is [string, number] => typeof e[1] === 'number' && now - e[1] < TOLD_DAY && e[0].length <= 160);
    for (const [k, at] of list.sort((a, b) => b[1] - a[1]).slice(0, TOLD_KEEP)) out.set(k, at);
  } catch { /* nothing kept */ }
  return out;
}
class Calls {
  /** `bot:epoch:number` → the call the owner has not looked at yet */
  marked = $state<Record<string, CallMark>>(kept());
  /** `workspace:conversation` → the journal number read up to (or seen past: on the screen, the tab hidden, the first sight) */
  private seen = new Map<string, number>();
  /** …and the number the tree says now, while a read is due */
  private due = new Map<string, { b: Bot; conv: string; to: number; tell: boolean }>();
  private timer: ReturnType<typeof setTimeout> | null = null;
  private reading = new Set<string>();
  /** the calls told (`bot:epoch:number` → when; kept in the tab), and the texts of the requests read (`workspace:conversation:epoch:number`) */
  private told = keptTold();
  private texts = new Map<string, string>();
  /** the toast of a call shown, by its conversation (`workspace:conversation`) — it goes when the conversation is opened */
  private toastOf = new Map<string, number>();
  /** The service's time (ms) a read back starts from — the latest change (`decided_at`, `acted_at`) of the rows heard; null — none heard or read */
  private cursor: number | null = null;
  private catching = false; private catchAgain = false; private primeAt = 0;
  /** The channel to the other tabs (null — none: the local storage says it) */
  private bus: BroadcastChannel | null = null;
  /** the calls not looked at yet: of a conversation, of a bot, of all the bots */
  of(ws: string, conv: string): number { let n = 0; for (const m of Object.values(this.marked)) if (m.ws === ws && m.conv === conv) n++; return n; }
  ofBot(id: string): number { let n = 0; for (const m of Object.values(this.marked)) if (m.bot === id) n++; return n; }
  get count(): number { return Object.keys(this.marked).length; }
  /** The tree and the screen against what was read: called by an effect of the app (App.svelte) whenever they change */
  watch() {
    const on = data.knows('bot_requests') === true; const bots = data.bots; const marked = this.marked;
    // (the service tells of the requests itself: no journal is read — what the tree says is taken as read, so a service rolled back reads on from here)
    const byHub = data.requestEvents();
    // (the hub is live — its frames are heard from now on: the cursor starts at the service's time of now, read once)
    if (byHub && data.hubLive && this.cursor === null) untrack(() => { if (!this.catching && Date.now() - this.primeAt > PRIME_GAP_MS) void this.catchUp(); });
    const off: string[] = []; const seen: string[] = [];
    // a call of a bot gone, or of a conversation its bot no longer has (closed), has nothing to be opened: it goes (once the bots are read)
    if (data.botsLoaded) for (const [key, m] of Object.entries(marked)) { const b = bots.find(x => x.id === m.bot); if (!b || b.workspace !== m.ws || !liveIds(b).has(m.conv)) off.push(key); }
    for (const b of bots) {
      const p = data.project(b.workspace);
      const level = on && !!p && (adapterOf(p)?.bot_requests ?? 0) >= 1;
      const knows = level && switchesOf(b).notify !== false; const ledger = level && data.ledgerShown(b.id);
      for (const conv of liveIds(b)) {
        const k = `${b.workspace}:${conv}`; const screen = onScreen(b, conv);
        // (the conversation opened: its calls are looked at)
        if (screen) for (const [key, m] of Object.entries(marked)) if (m.bot === b.id && m.ws === b.workspace && m.conv === conv) { off.push(key); seen.push(key); }
        const s = p?.sessions.find(x => x.id === conv); if (!s) continue;
        const last = typeof s.last_seq === 'number' && Number.isSafeInteger(s.last_seq) ? s.last_seq : 0;
        untrack(() => {
          const was = this.seen.get(k);
          if (was === undefined || byHub || !(knows || ledger) || screen || document.visibilityState !== 'visible' || last < was) { this.seen.set(k, last); this.due.delete(k); return; }
          if (last > was) { this.due.set(k, { b, conv, to: last, tell: knows }); this.arm(); }
        });
      }
    }
    // (…and the other tabs drop the calls looked at here)
    if (off.length) untrack(() => { this.unmark(off); this.tellOthers(seen); });
  }
  /** The push of a call (`bot_notify`, agents push.rs: its tag `notify-<bot>-<epoch>-<number>`) that the service worker hands every window of
   *  the app: the call is marked so even while the tab is hidden — the device shows the push's notification then, the app shows none of its
   *  own; with the tab seen the push is not shown, and the app tells the call as it tells one it read */
  pushed(d: { project?: unknown; id?: unknown; bot?: unknown; tag?: unknown; body?: unknown }) {
    const b = typeof d.bot === 'string' ? data.bot(d.bot) : null; const conv = d.id;
    if (!b || d.project !== b.workspace || typeof conv !== 'string' || !liveIds(b).has(conv) || typeof d.tag !== 'string') return;
    const pre = `notify-${b.id}-`; const m = d.tag.startsWith(pre) ? /^([A-Za-z0-9]{1,64})-(\d{1,16})$/.exec(d.tag.slice(pre.length)) : null;
    if (m) this.call(b, conv, `${m[1]}:${m[2]}`, lineText(d.body, 300), document.visibilityState === 'visible');
  }
  /** The hub's word of a row of a bot's ledger — heard as a row (`row`); the socket back or a snapshot in place of the frames missed — what
   *  they told is read back */
  heard(m: Record<string, unknown>) {
    if (!data.requestEvents()) return;
    if (m.kind === 'hub_open' || (m.kind === 'workspaces' && m.lagged === true)) { void this.catchUp(); return; }
    if (m.kind !== 'bot_request') return;
    const r = m.request; if (!r || typeof r !== 'object' || Array.isArray(r)) return;
    this.row(plainId(m.bot) ? data.bot(m.bot) : null, r as Record<string, unknown>);
  }
  /** A row of a bot's ledger heard — by the hub's frame, or read back (`catchUp`): its time moves the cursor; a call — a request `notify` decided
   *  `done`, not `interrupted`, of a living conversation of the bot — is told and marked; a hidden tab tells it too unless it went by push (`via`:
   *  the device showed it) */
  private row(b: Bot | null, q: Record<string, unknown>) {
    for (const v of [q.decided_at, q.acted_at]) if (typeof v === 'number' && Number.isSafeInteger(v) && v >= 0 && (this.cursor === null || v > this.cursor)) this.cursor = v;
    if (!b) return;
    const conv = q.chat; const n = q.request;
    if (q.kind !== 'notify' || q.state !== 'done' || q.interrupted === true || q.unsure === true) return;
    if (typeof conv !== 'string' || !liveIds(b).has(conv) || typeof q.epoch !== 'string' || !/^[A-Za-z0-9]{1,64}$/.test(q.epoch) || typeof n !== 'number' || !Number.isSafeInteger(n) || n < 0) return;
    const pushed = Array.isArray(q.via) && q.via.includes('push');
    this.call(b, conv, `${q.epoch}:${n}`, lineText(q.text, 300), document.visibilityState === 'visible' || !pushed);
  }
  /** Read back what the hub's frames missed — the rows of all the bots' ledgers changed since the cursor (less `SLACK_MS`), each heard as a
   *  frame; none heard yet — the first read takes the service's `now` alone. One read at a time: what asks meanwhile reads once more after it */
  private async catchUp() {
    if (this.catching) { this.catchAgain = true; return; }
    this.catching = true;
    try {
      do {
        this.catchAgain = false; this.primeAt = Date.now();
        if (!data.requestEvents()) return;
        const from = this.cursor;
        let got: unknown;
        try { got = await agents.botRequestsSince(from === null ? Number.MAX_SAFE_INTEGER : Math.max(0, from - SLACK_MS)); } catch { continue; }
        const g = got && typeof got === 'object' && !Array.isArray(got) ? (got as Record<string, unknown>) : {};
        // (the first read: the service's time of now is where the next starts — what the service has from before is no call)
        if (from === null) { const now = g.now; if (this.cursor === null && typeof now === 'number' && Number.isSafeInteger(now) && now >= 0) this.cursor = now; continue; }
        for (const e of Array.isArray(g.requests) ? g.requests : []) {
          if (!e || typeof e !== 'object' || Array.isArray(e)) continue;
          const x = e as Record<string, unknown>; const q = x.request;
          if (q && typeof q === 'object' && !Array.isArray(q)) this.row(plainId(x.bot) ? data.bot(x.bot) : null, q as Record<string, unknown>);
        }
      } while (this.catchAgain);
    } finally { this.catching = false; }
  }
  private arm() { if (!this.timer) this.timer = setTimeout(() => { this.timer = null; void this.readDue(); }, GAP_MS); }
  private async readDue() {
    const list = [...this.due.entries()]; this.due.clear();
    await Promise.all(list.map(([k, d]) => this.read(k, d.b, d.conv, d.to, d.tell)));
  }
  /** `tell` — the calls read are told and marked; without it the read is the ledger's alone */
  private async read(k: string, b: Bot, conv: string, to: number, tell: boolean) {
    if (this.reading.has(k)) { this.due.set(k, { b, conv, to, tell }); this.arm(); return; }
    const from = Math.max(this.seen.get(k) ?? to, to - TAIL);
    this.reading.add(k);
    try {
      const evs = await api.sessionEvents(b.workspace, conv, from, undefined, true);
      let upto = from;
      for (const e of evs as SessionEvent[]) { if (typeof e.seq === 'number' && e.seq > upto) upto = e.seq; this.take(k, b, conv, e, tell); }
      this.seen.set(k, Math.max(upto, this.seen.get(k) ?? 0));
    } catch { /* the next move of the tree reads it again */ }
    finally { this.reading.delete(k); }
  }
  private take(k: string, b: Bot, conv: string, e: SessionEvent, tell: boolean) {
    if (e.kind !== 'system' || e.subtype !== 'bot_request') return;
    const d = (e.data ?? {}) as Record<string, unknown>; const n = `${String(d.epoch ?? '')}:${String(d.request ?? '')}`;
    // (the bot asked, or the host answered: its ledger, while "Work" shows it, is read again)
    data.requestsChanged(b.id);
    if (d.op === 'asked') { if (this.texts.size > 400) this.texts.clear(); this.texts.set(`${k}:${n}`, lineText(d.text, 300)); return; }
    if (!tell || d.op !== 'outcome' || d.kind !== 'notify' || d.state !== 'done' || d.unsure === true) return;
    this.call(b, conv, n, this.texts.get(`${k}:${n}`) ?? '', true);
  }
  /** A call (`n` — `epoch:number`): one notification and one mark a call, none for the conversation on the screen; `tell` — the notification
   *  in the app too */
  private call(b: Bot, conv: string, n: string, text: string, tell: boolean) {
    const once = `${b.id}:${n}`; if (this.told.has(once) || this.marked[once]) return; this.remember([once]);
    // (its conversation is on the screen: looked at — here and in the other tabs)
    if (onScreen(b, conv)) { this.tellOthers([once]); return; }
    const m: Record<string, CallMark> = { ...this.marked, [once]: { bot: b.id, ws: b.workspace, conv, text, at: Date.now() } };
    const keys = Object.keys(m); if (keys.length > KEEP) for (const k of keys.sort((x, y) => m[x].at - m[y].at).slice(0, keys.length - KEEP)) delete m[k];
    this.marked = m; this.keep();
    if (!tell) return;
    const s = data.project(b.workspace)?.sessions.find(x => x.id === conv);
    const where = conv === b.chat_session ? t('bots.chat') : s ? s.label || s.title : '';
    // (a conversation's toast at a time: a new call of it takes the place of the one before)
    const tk = `${b.workspace}:${conv}`; const was = this.toastOf.get(tk); if (was !== undefined) toasts.drop(was);
    this.toastOf.set(tk, toast(text ? t('rq.call.toast', { bot: b.name, text }) : t('rq.call.toastBare', { bot: b.name, conv: where }), 'info', { label: t('rq.call.open'), run: () => ui.openBot(b.id, conv === b.chat_session ? 'chat' : conv) }, true));
  }
  /** the calls looked at (their conversation opened) or with nothing to open: their marks and toasts go */
  private unmark(keys: string[]) {
    const m = { ...this.marked }; let changed = false;
    for (const k of keys) {
      const x = m[k]; if (!x) continue; delete m[k]; changed = true;
      const tk = `${x.ws}:${x.conv}`; const id = this.toastOf.get(tk); if (id !== undefined) { toasts.drop(id); this.toastOf.delete(tk); }
    }
    if (changed) { this.marked = m; this.keep(); }
  }
  private keep() { if (forgetting()) return; try { sessionStorage.setItem(STORE, JSON.stringify(this.marked)); } catch { /* the page's memory alone */ } }
  /** The other tabs of "Agents" — a call looked at in one goes from all: its marks and its toast */
  listen() {
    if (typeof window === 'undefined') return;
    try { if (typeof BroadcastChannel === 'function') { this.bus = new BroadcastChannel(BUS); this.bus.onmessage = (e) => this.seenElsewhere(e.data); return; } } catch { this.bus = null; }
    window.addEventListener('storage', (e) => { if (e.key !== SEEN_KEY || !e.newValue) return; try { this.seenElsewhere(JSON.parse(e.newValue)); } catch { /* not a word of ours */ } });
  }
  /** calls looked at here (their conversation on the screen): said to the other tabs */
  private tellOthers(keys: string[]) {
    if (!keys.length) return;
    if (this.bus) { try { this.bus.postMessage({ seen: keys }); } catch { /* no tab listens */ } return; }
    try { if (!forgetting()) localStorage.setItem(SEEN_KEY, JSON.stringify({ seen: keys, at: Date.now() })); } catch { /* no other tab hears it */ }
  }
  /** calls looked at in another tab: told here too (a frame or a push of them coming later tells nothing), their marks and toasts go */
  private seenElsewhere(d: unknown) {
    const list = d && typeof d === 'object' && Array.isArray((d as { seen?: unknown }).seen) ? (d as { seen: unknown[] }).seen : [];
    const keys = list.filter((k): k is string => typeof k === 'string' && k.length > 0 && k.length <= 160).slice(0, TOLD_KEEP);
    if (!keys.length) return;
    this.remember(keys); this.unmark(keys);
  }
  /** calls told: kept in the tab — a day, the last `TOLD_KEEP` */
  private remember(keys: string[]) {
    const now = Date.now(); for (const k of keys) this.told.set(k, now);
    for (const [k, at] of this.told) if (now - at >= TOLD_DAY) this.told.delete(k);
    if (this.told.size > TOLD_KEEP) for (const [k] of [...this.told].sort((a, b) => a[1] - b[1]).slice(0, this.told.size - TOLD_KEEP)) this.told.delete(k);
    try { if (!forgetting()) sessionStorage.setItem(TOLD_STORE, JSON.stringify(Object.fromEntries(this.told))); } catch { /* the page's memory alone */ }
  }
}
export const calls = new Calls();
hubTaps.add((m) => calls.heard(m));
calls.listen();
