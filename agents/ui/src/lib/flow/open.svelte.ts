// The workflows as the page holds them: `flows` — what the service says of all of them, `OpenFlow` — one that is open: its scheme with the owner's edits, its
// saving, the run that is shown. Every layout reads the same object, so an unfolded phone goes on where the folded one was.
//
// Read as the jobs of a bot are (jobsState.svelte.ts): whoever shows a thing holds it, one read of a body at a time, one more after it if something asked
// meanwhile; a read that failed keeps the old value and says so beside it. The hub only says "changed" (its frame `flow`); what it said while its socket was down
// is lost, so everything held is read again when it comes back. What a command answers is taken at once, and a read that was on its way then is thrown away.
import { untrack } from 'svelte';
import { flowApi, holdPresses, insist, sendAnswer, saveBeforeRetry, refusalWords, randomKey, stepName, oneLine, SIZE, unheard, type Circle, type Flow, type FlowRow, type FlowsList, type NewFlow, type Problem, type Refused, type Run, type RunOpen, type RunStep, type StepOpen } from '../flowsLite';
import { OfflineError, type Bot } from '../api';
import { data, hubTaps, ui } from '../state.svelte';
import { logic } from '../logic.svelte';
import { lasting } from '../lasting.svelte';
import { toast } from '../toast.svelte';
import { t } from '../i18n';
import { Edits, type Base, type Fields, type Saving, type Unsent } from './edits';
import { agedAt, aloneOps, applyAll, backs, behindOps, copyOps, exitsOf, goesBack, insertOps, into, keepRounds, keyOf, MAX, modeOf, ownMode, refusal, removeOps, ringsLost, ROUNDS, sameScheme, sameWays, stepOf, swapOps, tame, type Aged, type Arrow, type Exit, type Graph, type Lost, type Op, type Step, type Why } from './graph';
import type { Pt, View } from './glass';
import { faultWords, lookOf, noWords, problemWords, wsDown, wsGone, type Look } from './say';

/** `at`: when the answer came, ms of this device; 0 — none yet. */
export interface Slot<T> { value: T | null; err: string; loading: boolean; at: number }
/** Where a step goes: into these arrows (all of them lead to one step) · behind an open end · before a step (an arrow pulled out of its left end) · alone. `at`, `free` —
 *  a place of the world, when the owner has shown one; it is taken only where he has placed the cards himself. */
export type AddAt = { arrows: Arrow[] } | { from: string; exit: Exit; at?: Pt | null } | { to: string; at?: Pt | null } | { free: Pt | null };
/** The kinds a new step can be of, in the order they are offered. */
export const NEW_KINDS = ['agent', 'bot', 'condition', 'ask', 'send'] as const;
/** What the service carries out besides the schemes of before: circles, a bot as a step, a start by an event or an address. One of before refuses such a scheme: none of it is offered then. */
export const knows = (what: 'rounds' | 'bots' | 'starts'): boolean => data.knows(`flow_${what}`) === true;
/** a start that waits for something, and is switched on and off */
export const byItself = (how: unknown): boolean => how === 'schedule' || how === 'event' || how === 'webhook';
export interface Block { words: string; step: string | null; ws: boolean }

const none = <T>(): Slot<T> => ({ value: null, err: '', loading: false, at: 0 });
/** when what the service said of a run or of a step came (ms): its clock counts on from then, no clock of two computers is compared */
const came = new WeakMap<object, number>();
const clocked = (o: RunOpen, at: number) => { came.set(o.run, at); for (const s of o.steps) came.set(s, at); };
const rowOf = ({ graph: _graph, ...row }: Flow): FlowRow => row;
const NOTHING: Graph = { v: 1, placed: false, steps: [], arrows: [] };
/** What a problem says is not written is written by now: the service judged the last save, and the next one leaves when the typing rests. Till then its words would stand under a filled field. */
const written = (s: Step, code: string): boolean => { const has = (v: unknown) => typeof v === 'string' && !!v.trim(); return code === 'task' ? has(s.task) : code === 'bot' ? has(s.bot) : code === 'question' ? s.by === 'words' || has(s.question) : code === 'words' ? s.by !== 'words' || (Array.isArray(s.words) && s.words.length > 0) : code === 'nothing' && s.kind === 'send' && has(s.text); };
/** What is not saved when the page goes to the background: a phone takes it down there without a word, and `beforeunload` never comes. */
const KEPT = 'agents.flowEdits:';
const kept = {
  get(id: string): Unsent | null { try { const v = JSON.parse(localStorage.getItem(KEPT + id) ?? 'null') as Unsent | null; return v && typeof v.rev === 'number' && Array.isArray(v.ops) && !!v.fields && typeof v.fields === 'object' ? v : null; } catch { return null; } },
  put(id: string, v: Unsent | null) { try { if (v) localStorage.setItem(KEPT + id, JSON.stringify(v)); else localStorage.removeItem(KEPT + id); } catch { /* (no room for it: the save itself goes on) */ } },
};

/** One body of the service. */
class Read<T> {
  slot = $state.raw<Slot<T>>(none<T>());
  /** when it was last asked for, ms */
  asked = 0;
  #holds = 0; #busy = false; #again = false; #turn = 0;
  #ask: () => Promise<T>; #got: (v: T) => void; #failed: (e: Refused) => string; #also: () => boolean;
  /** `also` — it counts as shown by this too, besides the ones that hold it */
  constructor(ask: () => Promise<T>, failed: (e: Refused) => string, got: (v: T) => void = () => {}, also: () => boolean = () => false) { this.#ask = ask; this.#failed = failed; this.#got = got; this.#also = also; }
  get held() { return this.#holds > 0 || this.#also(); }
  hold(): () => void { this.#holds++; void this.read(); let on = true; return () => { if (on) { on = false; this.#holds--; } }; }
  /** What is known is newer than a read on its way: that one is thrown away and done again. */
  outdate() { this.#turn++; }
  put(value: T) { this.outdate(); this.slot = { value, err: '', loading: this.#busy, at: Date.now() }; }
  /** another thing is shown from now on */
  clear() { this.outdate(); this.slot = { ...none<T>(), loading: this.#busy }; }
  async read(): Promise<void> {
    if (this.#busy) { this.#again = true; return; }
    this.#busy = true; this.asked = Date.now(); const turn = this.#turn; const set = (s: Partial<Slot<T>>) => { this.slot = { ...untrack(() => this.slot), ...s }; }; set({ loading: true });
    try { const v = await this.#ask(); if (turn !== this.#turn) this.#again = true; else { set({ value: v, err: '', at: Date.now() }); this.#got(v); } }
    catch (e) { if (turn !== this.#turn) this.#again = true; else set({ err: this.#failed(e as Refused) }); }
    this.#busy = false; const more = this.#again && this.held; this.#again = false; if (more) void this.read(); else set({ loading: false });
  }
}

const VIEW_KEY = 'agents.flowView', LAID_KEY = 'agents.flowLaid';
const NO_RIGHTS: FlowsList['rights'] = {};
/** what waits for the owner, then what works or stands, then failures nobody has closed, then the rest */
const rank = (r: FlowRow) => (!r.last?.open ? 3 : r.last.state === 'waiting' ? 0 : r.last.state === 'failed' ? 2 : 1);

class Flows {
  #list = new Read<FlowsList>(() => flowApi.list(), (e) => refusalWords(e), (v) => { const at = Date.now(); this.#skew = v.now - at / 1000; for (const r of v.flows) if (r.last) came.set(r.last, at); });
  #known = new Map<string, OpenFlow>();
  /** the clock of what is drawn, ms of this device: every second while a step that is shown works, else every half a minute */
  #tick = $state(Date.now()); #skew = $state(0); #beat: ReturnType<typeof setTimeout> | null = null;
  choice = $state<'canvas' | 'strip'>((() => { try { return localStorage.getItem(VIEW_KEY) === 'strip' ? 'strip' : 'canvas'; } catch { return 'canvas'; } })());
  /** how the strip is laid: cards side by side, or its second look, the steps as a list from top to bottom — on this device, for every workflow, on its page and on that of a run */
  #laid = $state<'strip' | 'list' | null>((() => { try { const v = localStorage.getItem(LAID_KEY); return v === 'list' || v === 'strip' ? v : null; } catch { return null; } })());
  /** (until the owner has chosen on this device: on a phone the list, in "Strip" of a wider screen the strip) */
  get laid(): 'strip' | 'list' { return this.#laid ?? (ui.isPhone ? 'list' : 'strip'); }
  /** in the order of the list; one with an id twice is one */
  readonly rows = $derived.by((): FlowRow[] => {
    const seen = new Set<string>(), all = (this.#list.slot.value?.flows ?? []).filter((r) => !seen.has(r.id) && !!seen.add(r.id));
    return all.sort((a, b) => { const k = rank(a); return k - rank(b) || (k === 0 ? a.last!.since - b.last!.since : b.updated_at - a.updated_at) || (a.id < b.id ? -1 : 1); });
  });

  get list(): Slot<FlowsList> { return this.#list.slot; }
  get rights(): FlowsList['rights'] { return this.#list.slot.value?.rights ?? NO_RIGHTS; }
  /** seconds on the service's clock */
  get now(): number { return this.#tick / 1000 + this.#skew; }
  /** the owner's clock, on which the schedules run: `[from unix, minutes ahead of UTC]`; its name, null — none is set */
  get offsets(): [number, number][] { return this.#list.slot.value?.utc_offsets ?? []; }
  get zone(): string | null { return this.#list.slot.value?.timezone ?? null; }
  /** the work of a run or a step in seconds, counting on while it works */
  worked(x: Pick<Run | RunStep, 'worked_s' | 'state'>): number { const at = x.state === 'working' ? came.get(x) : undefined; return x.worked_s + (at === undefined ? 0 : Math.max(0, (this.#tick - at) / 1000)); }
  /** from 600 to 859 px alone */
  choose(v: 'canvas' | 'strip') { this.choice = v; try { localStorage.setItem(VIEW_KEY, v); } catch { /* (the choice lives as long as the app does) */ } }
  lay(v: 'strip' | 'list') { this.#laid = v; try { localStorage.setItem(LAID_KEY, v); } catch { /* (as above) */ } }

  /** the list is on the screen */
  watch(): () => void { return untrack(() => { const drop = this.#list.hold(); this.wake(); return drop; }); }
  /** the rights, the clock and the zone of the section: a workflow opened by an address needs them without the list */
  need() { const l = this.#list; if (!l.held && Date.now() - l.asked > (l.slot.value ? 600_000 : 10_000)) void l.read(); }
  reload() { void this.#list.read(); }
  /** one object for an id as long as the app lives (opened by an address it is made in an effect of the page: lasting.svelte.ts) */
  open(id: string): OpenFlow { return untrack(() => { let f = this.#known.get(id); if (!f) this.#known.set(id, (f = lasting(() => new OpenFlow(id)))); return f; }); }
  async create(b: NewFlow): Promise<Flow> { const f = await flowApi.create(b); this.#list.outdate(); this.open(f.id).made(f); return f; }
  async remove(id: string): Promise<void> {
    // (said before it is asked for: the hub's word that it is gone may be here before the answer, and that would be "on another device". An answer that was lost may have been a yes)
    const f = this.open(id); f.erasedHere = true;
    try { await flowApi.remove(id); } catch (e) { if ((e as Refused).status !== 404) { if (!unheard(e)) f.erasedHere = false; throw e; } }
    f.erased(); this.#list.outdate(); const v = this.#list.slot.value; if (v) this.#list.slot = { ...this.#list.slot, value: { ...v, flows: v.flows.filter((r) => r.id !== id) } };
  }
  /** the engines a step can run on in this workspace, Claude Code and Codex first; the workspace does not run or has not said — all of them */
  /** the bots of a workspace, in the order of their list */
  bots(ws: string): Bot[] { return data.bots.filter((b) => b.workspace === ws); }
  engines(ws: string): string[] {
    const list = data.engines[ws], up = data.project(ws)?.status === 'running', all = Object.keys(this.rights);
    const ids = [...['claude', 'codex'].filter((x) => all.includes(x)), ...all.filter((x) => x !== 'claude' && x !== 'codex')];
    return up && list ? ids.filter((x) => list.some((e) => e.id === x && e.installed)) : ids;
  }
  /** the scheme of an open workflow that has this step; null — none is known */
  schemeWith(step: string): Graph | null { if (step) for (const f of this.#known.values()) { const g = f.graph; if (g && stepOf(g, step)) return g; } return null; }
  /** what an open workflow has learned goes into the list too: back in it, the name is the new one at once */
  keep(row: FlowRow) { const s = this.#list.slot, v = s.value; if (v) this.#list.slot = { ...s, value: { ...v, flows: v.flows.some((r) => r.id === row.id) ? v.flows.map((r) => (r.id === row.id ? row : r)) : [...v.flows, row] } }; }

  // ---- what changes by itself
  /** the hub: `flow` — a workflow changed (`rev`, 0: it is gone) or a run of it (`run`) */
  frame(m: Record<string, unknown>) {
    if (m.kind === 'workspaces' && Array.isArray(m.projects)) this.#heard = new Set((m.projects as Record<string, unknown>[]).filter((p) => p?.hub === true).map((p) => p.name));
    if (m.kind === 'flow') { if (typeof m.flow !== 'string' || typeof m.rev !== 'number') return; if (this.#list.held) void this.#list.read(); this.#known.get(m.flow)?.frame(m.rev, typeof m.run === 'number' ? m.run : null); }
    // the socket is back, or the hub has skipped frames this page was too slow for: all that is shown is read again, what is not saved goes
    else if (m.kind === 'hub_open' || (m.kind === 'workspaces' && m.lagged === true)) { if (this.#list.held) void this.#list.read(); for (const f of this.#known.values()) f.again(); }
    // a channel was switched off, deleted, made: the problems of the schemes are other ones
    else if (m.kind === 'notify') this.#recount();
    // the service begins to hear a workspace — it has just started, or the service has: till now nobody could be asked which engines are there
    else if (m.kind === 'project' && !this.#heard.has(m.name)) { this.#heard.add(m.name); this.#recount(m.name); }
  }
  /** the workspaces the service hears */
  #heard = new Set<unknown>();
  /** what stands in the way of the schemes — of all, or of those in one workspace — is asked anew */
  #recount(ws?: unknown) { if (this.#list.held && (ws === undefined || this.rows.some((r) => r.workspace === ws))) void this.#list.read(); for (const f of this.#known.values()) if (ws === undefined || f.ws === ws) f.recount(); }
  /** Something is shown, or began to work: the clock runs from now. */
  wake() { this.#tick = Date.now(); this.#wind(); }
  #wind() {
    if (this.#beat) clearTimeout(this.#beat); this.#beat = null; const shown = [...this.#known.values()].filter((f) => f.held); if (!shown.length && !this.#list.held) return;
    this.#beat = setTimeout(() => {
      const now = Date.now(), fast = shown.some((f) => f.counts); if (fast || now - this.#tick >= 30_000) this.#tick = now;
      // accounts, engines and prices change without a frame: once a minute; without the hub — the list every 10 s, a run in progress every 5
      if (document.visibilityState !== 'hidden') { const hub = data.hubLive; if (!this.#list.held) this.need(); else if (now - this.#list.asked >= (hub ? 60_000 : 10_000)) void this.#list.read(); for (const f of shown) f.poll(now, hub); }
      this.#wind();
    }, shown.some((f) => f.counts) ? 1000 : 5000);
  }
  /** the page goes away, the network is back */
  saveAll() { for (const f of this.#known.values()) f.saveNow(); }
  /** …and what is not saved by then is written down on the device */
  keepAll() { for (const f of this.#known.values()) f.keep(); }
  /** some edit has nowhere to go: leaving now loses it */
  get adrift(): boolean { return [...this.#known.values()].some((f) => f.adrift); }
}

export class OpenFlow {
  readonly id: string;
  #edits: Edits | null = null;
  /** one more at every change of `#edits`, which is plain code */
  #v = $state(0);
  #row = $state.raw<FlowRow | null>(null);
  #scheme = new Read<Flow>(() => flowApi.one(this.id), (e) => { if (e.status === 404) this.#lose(); return this.words(e); }, (f) => this.#heard(f));
  #shown = new Read<RunOpen>(() => flowApi.run(this.id, this.#want), (e) => { if (e.status === 404) this.runGone = true; this.#stand(); return this.words(e); }, (o) => this.#heardRun(o), () => this.held && this.#want > 0);
  #runs = new Read<Run[]>(async () => (await flowApi.runs(this.id, Math.max(...this.#limits))).runs, (e) => this.words(e), (l) => { const at = Date.now(); for (const r of l) came.set(r, at); });
  #step = new Read<StepOpen>(() => flowApi.step(this.id, this.#want, this.#stepId), (e) => this.words(e), () => {}, () => this.#steps > 0 && this.#stepAs !== '');
  /** the run `#shown` is of; the step `#step` is of, and the words that tell whether it has changed; how many runs those who show the list ask for */
  #want = 0; #stepId = ''; #stepAs = ''; #steps = 0; #limits: number[] = [];
  /** the run the owner picked; the one that is on the cards by itself: the open one, or the one that ended while the workflow was on the screen */
  #picked = $state<number | null>(null); #here = $state<number | null>(null);
  /** the open run the owner has sent off the cards ("To the scheme"): the pill, an answer or a start brings
  it back */
  #away = $state<number | null>(null);
  /** the open run that was on the cards when the page was left: if it has ended meanwhile, it is not put before the owner by itself */
  #left: number | null = null;
  #busy = $state<'' | 'start' | 'stop'>(''); #said = $state.raw<{ words: string; step: string } | null>(null); #answering = $state('');
  /** the words of the last save that failed, while it is not made good (`again` — it is sent again by itself: no connection, a service that could not write); "saved"
   *  is said for two seconds */
  #trouble = $state<{ kind: 'away' | 'refused'; words: string; again: boolean } | null>(null); #saved = $state(false); #savedT: ReturnType<typeof setTimeout> | null = null;
  #told = new Set<string>(); #push: { tag: string; at: Record<string, [number, number]> } | null = null; #looks = new Map<string, { text: string; look: Look }>();

  /** deleted, here or on another device; `erasedHere` — here */
  gone = $state(false); erasedHere = $state(false);
  /** the run the owner picked is not kept any more */
  runGone = $state(false);
  /** The view goes with the run. The canvas and the pages of the strip read and write it. */
  follow = $state(true);
  // ---- what the eye keeps, whatever layout is on the screen
  sel = $state<string | null>(null);
  panel = $state<'' | 'runs' | 'step'>('');
  view = $state.raw<View | null>(null);
  /** Set by the canvas while it is on the screen: places for the steps that have none, in a scheme the owner has placed himself. */
  spots: ((g: Graph) => Record<string, [number, number]>) | null = null;

  constructor(id: string) { this.id = id; }

  // ---------- the workflow
  /** as the service last said it, with what is not saved yet on top */
  readonly row = $derived.by((): FlowRow | null => { void this.#v; const r = this.#row, f = this.#edits?.fields, l = this.problems; return r && ((f && Object.keys(f).length) || l.length < r.problems.length) ? { ...r, ...f, problems: l } : r; });
  get ready(): boolean { void this.#v; return this.#edits !== null; }
  get err(): string { return this.#scheme.slot.err; }
  get ws(): string { return this.#row?.workspace ?? ''; }
  words = (e: unknown): string => refusalWords(e, untrack(() => this.ws));

  readonly #tamed = $derived.by(() => { void this.#v; const g = this.#edits?.graph ?? null; return g ? tame(g) : { graph: null, odd: false }; });
  /** the scheme of the run that is shown, as it runs: a strip of a run is drawn from it */
  readonly runGraph = $derived.by((): Graph | null => { const n = this.#picked ?? this.#here, o = this.#shown.slot.value; return n !== null && o?.run.n === n && o.graph ? tame(o.graph).graph : null; });
  /** the present one with the owner's edits; null — it is not read yet (`ready`) or cannot be read (`unreadable`) */
  get graph(): Graph | null { return this.#tamed.graph; }
  /** what the canvas draws: of a past run its own copy, else the present scheme */
  get drawn(): Graph | null { return this.past ? this.runGraph : this.graph; }
  /** not '': nothing can be edited */
  get locked(): '' | 'past' | 'odd' | 'unreadable' { return this.past ? 'past' : this.ready && !this.graph ? 'unreadable' : this.#tamed.odd ? 'odd' : ''; }

  /** the service's word; while the save is on its way nothing is said of a step that is not there any more, nor of a field that is filled by now */
  readonly problems = $derived.by((): Problem[] => { const g = this.graph; return (this.#row?.problems ?? []).filter((p) => { if (!p.step || !g) return true; const s = stepOf(g, p.step); return !!s && !written(s, p.code); }); });
  /** the first problem of a step, short: at the step itself; `whole` — with its name and what to do; `but` — a code that is said elsewhere already */
  fault(id: string, whole = false, but = ''): string { const p = this.problems.find((x) => x.step === id && x.code !== but); return !p ? '' : whole ? problemWords(p, this.graph, this.ws) : faultWords(p, this.ws); }
  /** why "Start" is grey — the service's word, or a workspace that is gone or does not run —; `step` — where to mend it, `ws` — the workspace has to be started. The
   *  same object while it says the same: the tree of the workspaces is a new one at every frame of the hub */
  readonly block = $derived.by((): Block | null => {
    const ws = this.ws, p = this.problems.find((x) => x.holds === 'start'), down = !!ws && wsDown(ws);
    const now: Block | null = p ? { words: problemWords(p, this.graph, ws), step: p.step || null, ws: false } : wsGone(ws) ? { words: t('fl.p.workspace_gone', { workspace: ws }), step: null, ws: false } : down ? { words: t('fl.r.workspace_stopped', { workspace: ws }), step: null, ws: true } : null;
    const was = this.#blocked; return (this.#blocked = was && now && was.words === now.words && was.step === now.step && was.ws === now.ws ? was : now);
  });
  #blocked: Block | null = null;

  // ---------- the owner's edits
  /** One act: one step of undo. Where the owner has placed the cards himself, a step without a place gets one with the next act that changes the shape of the scheme. */
  #act(ops: Op[], tag = '', shape = true): Why | null {
    const e = this.#edits; if (!e || !this.graph || this.locked || this.gone) return 'gone';
    // (a circle an act goes through stands again behind it; one it has broken for good is said)
    ops = keepRounds(e.graph, ops); const broken = ringsLost(e.graph, ops), was = e.graph;
    const dry = applyAll(e.graph, ops); if (dry.lost.length) return dry.lost[0].why; if (dry.graph === e.graph) return null;
    if (shape && dry.graph.placed && this.spots) { const at = this.spots(dry.graph); if (Object.keys(at).length) ops = [...ops, { op: 'place', at }]; }
    if (!tag) this.#push = null; this.#said = null; this.clear(); e.edit(ops, tag); for (const a of broken) { const s = stepOf(was, a.to); if (s) toast(t('fl.ring.gone', { step: stepName(s) }), 'info'); } return null;
  }
  #tidySel() { const g = this.graph; if (this.sel && g && !this.past && !stepOf(g, this.sel)) this.sel = null; }

  /** The kinds the chooser offers at a place, each with the words why it cannot stand there ('' — it can). */
  offer(at: AddAt): { kind: string; why: string }[] {
    const g = this.graph; if (!g) return [];
    const full = g.steps.length >= MAX.steps ? t('fl.no.steps') : '', alone = !('arrows' in at) && !('from' in at);
    const before = this.#before(g, at), brings = (s: Step | null) => s?.kind === 'agent' || s?.kind === 'bot' || (s?.kind === 'start' && (s.how === 'event' || s.how === 'webhook')), checks = !alone && before.some((id) => brings(stepOf(g, id)));
    // (into an arrow back goes what goes round with the others: a message ends its way)
    const round = 'arrows' in at && at.arrows.some((a) => a.max !== undefined);
    return NEW_KINDS.filter((kind) => kind !== 'bot' || knows('bots')).map((kind) => ({ kind, why: full || (kind === 'condition' && !checks ? t('fl.no.nothing') : kind === 'send' && ('to' in at || round) ? t('fl.no.send') : kind === 'bot' && !flows.bots(this.ws).length ? t('fl.no.bots') : '') }));
  }
  /** the steps before a place, the nearest first */
  #before(g: Graph, at: AddAt): string[] {
    const seen: string[] = 'arrows' in at ? [...new Set(at.arrows.map((a) => a.from))] : 'from' in at ? [at.from] : [];
    for (let i = 0; i < seen.length; i++) for (const a of into(g, seen[i])) if (!seen.includes(a.from)) seen.push(a.from);
    return seen;
  }
  /** What a new step contains: an agent works on the engine of the nearest one before it, with the rights every new step has there (graph.ts `modeOf`), whatever that one was given; a condition asks
   *  that agent if nobody asks him yet. */
  #fresh(g: Graph, kind: string, at: AddAt): Step {
    const base = { id: `s${randomKey(8)}`, kind, name: '' }, before = this.#before(g, at).map((id) => stepOf(g, id)!).filter(Boolean);
    if (kind === 'agent') {
      const like = before.find((s) => s.kind === 'agent'), engine = (like?.engine as string) || flows.engines(this.ws)[0] || 'claude';
      return { ...base, engine, model: like?.model ?? '', effort: like?.effort ?? '', account: like?.account ?? '', mode: modeOf(engine, flows.rights), task: '' };
    }
    // (the main chat stays the owner's own till he says otherwise)
    // (the step is called after the bot: `set` keeps it so)
    if (kind === 'bot') { const b = flows.bots(this.ws)[0]; return { ...base, name: oneLine(b?.name, SIZE.name), bot: b?.id ?? '', chat: 'own', task: '' }; }
    if (kind === 'condition') {
      const near = 'arrows' in at ? at.arrows.map((a) => a.from) : 'from' in at ? [at.from] : [], asks = (s: Step | null) => s?.kind === 'condition' && s.by !== 'words';
      const free = near.length === 1 && ['agent', 'bot'].includes(stepOf(g, near[0])?.kind ?? '') && !g.arrows.some((a) => a.from === near[0] && asks(stepOf(g, a.to)));
      return { ...base, by: free ? 'agent' : 'words', question: '', words: [], has: true };
    }
    return kind === 'ask' ? { ...base, question: '' } : { ...base, to: 'phone', channel: '', text: '', with_answer: true };
  }
  /** A new step, chosen; or why there is none. */
  add(at: AddAt, kind: string): { id: string } | { why: Why } {
    const g = this.graph; if (!g || this.locked) return { why: 'gone' };
    if (g.steps.length >= MAX.steps) return { why: 'many' };
    // (the arrows were taken when the chooser opened: another device may have cut them since)
    const have = new Set(g.arrows.map(keyOf)); if ('arrows' in at) { at = { arrows: at.arrows.filter((a) => have.has(keyOf(a))) }; if (!at.arrows.length) return { why: 'gone' }; }
    const s = this.#fresh(g, kind, at), spot = 'free' in at ? at.free : 'at' in at ? at.at : null; const step: Step = g.placed && spot ? { ...s, x: Math.round(spot.x), y: Math.round(spot.y) } : s;
    const end = exitsOf(kind)[0]; if ('to' in at && end === undefined) return { why: 'send' };
    const ops = 'arrows' in at ? insertOps(at.arrows, step) : 'from' in at ? behindOps(at.from, at.exit, step) : 'to' in at ? [...aloneOps(step), { op: 'link', arrow: { from: step.id, exit: end, to: at.to } } as Op] : aloneOps(step);
    const why = this.#act(ops); if (why) return { why }; this.sel = step.id; return { id: step.id };
  }
  /** Its neighbours are joined where that keeps the sense (graph.ts `removeOps`). "Start" stays. */
  remove(id: string) { const g = this.graph; if (g) this.#act(removeOps(g, id)); }
  copy(id: string): { id: string } | { why: Why } {
    const g = this.graph; if (!g) return { why: 'gone' }; if (g.steps.length >= MAX.steps) return { why: 'many' };
    const next = `s${randomKey(8)}`, ops = copyOps(g, id, next); if (!ops.length) return { why: 'gone' };
    const why = this.#act(ops); if (why) return { why }; this.sel = next; return { id: next };
  }
  /** why an arrow cannot be; an arrow to a step that stands before leads back, where the service knows circles */
  refusal(from: string, exit: Exit, to: string): Why | null { const g = this.graph; return g ? refusal(g, from, exit, to, knows('rounds')) : 'gone'; }
  connect(from: string, exit: Exit, to: string): Why | null {
    const g = this.graph; if (!g || this.locked) return 'gone'; const why = this.refusal(from, exit, to); if (why) return why;
    return this.#act([{ op: 'link', arrow: goesBack(g, from, to) ? { from, exit, to, max: ROUNDS.first, then: ROUNDS.then } : { from, exit, to } }]);
  }
  /** how many rounds an arrow back allows, and what is done behind them */
  turn(a: Arrow, v: { max?: number; then?: string }) { this.#act([{ op: 'turn', arrow: a, max: v.max ?? a.max ?? ROUNDS.first, then: v.then ?? a.then ?? ROUNDS.then }], '', false); }
  /** Where the circle of an arrow back stands in the run on the cards; null — none is on them, or it has no such circle. */
  ring(a: Arrow): Circle | null { const n = this.#picked ?? this.#here, o = this.#shown.slot.value; return n !== null && o?.run.n === n ? (o.circles ?? []).find((c) => c.from === a.from && c.to === a.to && c.exit === a.exit) ?? null : null; }
  /** whether the step was begun by an arrow back: the first one of a circle that is past its first round */
  cameBack(id: string): boolean { const n = this.#picked ?? this.#here, o = this.#shown.slot.value; return n !== null && o?.run.n === n && (o.circles ?? []).some((c) => c.to === id && c.round > 1); }
  /** the arrows back of the drawn scheme that leave a step */
  backsOf(id: string): Arrow[] { const g = this.drawn; return g ? backs(g).filter((a) => a.from === id) : []; }
  /** why `add`, `copy` or `connect` did nothing, in words; '' — nothing is said */
  whyWords(why: Why, from = '', to = ''): string { const g = this.graph; return !g ? '' : why === 'many' && g.steps.length >= MAX.steps ? t('fl.no.steps') : noWords(why, g, from, to); }
  cut(a: Arrow) { this.#act([{ op: 'cut', arrow: a }]); }
  swap(id: string, to: 'earlier' | 'later') { const g = this.graph; if (g) this.#act(swapOps(g, id, to)); }
  /** The cards stand where they are put. The first of them fixes all: `at` then has a place for each. `tag` — goes on with the last step of undo (a card pushed by the
   *  arrow keys) until `seal`. */
  place(at: Record<string, [number, number]>, tag = '') {
    const all = tag && this.#push?.tag === tag ? { ...this.#push.at, ...at } : at; const ops: Op[] = [{ op: 'place', at: Object.fromEntries(Object.entries(all).map(([id, [x, y]]) => [id, [Math.round(x), Math.round(y)]])) }];
    if (!this.#act(ops, tag) && tag) this.#push = { tag, at: all };
  }
  /** the cards arrange themselves again */
  tidy() { this.#act([{ op: 'free' }]); }
  /** Fields of a step. `typing` — one key after another in one field: one step of undo until `seal`. A schedule the owner chooses by his own hand is switched on in the same save; one that is
   *  switched off stays so when its hour changes. The rights go with the engine, in the same act — unless the owner has chosen them in this step himself; and the name with the bot, until the owner
   *  calls the step otherwise (`name_own`, a mark of the page's own as `mode_own` is). */
  set(id: string, values: Record<string, unknown>, typing = false) {
    const g = this.graph, was = g && stepOf(g, id); if (!was) return; const mode = was.mode ?? 'ask';
    if ('mode' in values) { if (values.mode !== mode) values = { ...values, mode_own: true }; } else if (typeof values.engine === 'string' && values.engine !== was.engine && !ownMode(was, flows.rights)) values = { ...values, mode: modeOf(values.engine, flows.rights) };
    if (was.kind === 'bot') {
      const called = (b: unknown) => oneLine(flows.bots(this.ws).find((x) => x.id === b)?.name, SIZE.name), own = 'name' in values ? oneLine(values.name, SIZE.name) : '';
      if ('name' in values) values = { ...values, name: own || called(was.bot), name_own: (own && own !== called(was.bot)) || undefined }; else if (typeof values.bot === 'string' && !was.name_own) values = { ...values, name: called(values.bot) };
    }
    const keys = Object.keys(values).filter((k) => JSON.stringify(was[k] ?? null) !== JSON.stringify(values[k] ?? null)); if (!keys.length) return;
    if (this.#act(keys.map((key): Op => ({ op: 'set', id, key, value: values[key] })), typing && keys.length === 1 ? `${id}|${keys[0]}` : '', !typing)) return;
    if (was.kind === 'start' && keys.includes('how') && byItself(values.how) && !this.row?.enabled) this.patch({ enabled: true });
  }
  /** the field is left, the key is up, the card is let go */
  seal() { this.#push = null; this.#edits?.seal(); }
  undo(): boolean { return this.#turn('undo'); }
  redo(): boolean { return this.#turn('redo'); }
  #turn(way: 'undo' | 'redo'): boolean {
    const e = this.#edits; if (!e || this.locked || !(way === 'undo' ? this.canUndo : this.canRedo)) return false; this.seal(); this.#said = null; this.clear();
    const done = e[way](); if (!done) toast(t('fl.undoLate'), 'info'); return done;
  }
  get canUndo(): boolean { void this.#v; return !this.locked && !!this.#edits?.done.length; }
  get canRedo(): boolean { void this.#v; return !this.locked && !!this.#edits?.undone.length; }
  /** Fields of the workflow itself: saved the same way, no step of undo. A name that was emptied goes back to what it was. */
  patch(v: Fields) {
    const e = this.#edits, r = this.row; if (!e || !r || this.gone) return; const f: Fields = { ...v };
    if (f.name !== undefined) { f.name = oneLine(f.name, SIZE.name); if (!f.name) delete f.name; }
    for (const k of Object.keys(f) as (keyof Fields)[]) if (f[k] === undefined || f[k] === r[k]) delete f[k];
    if (Object.keys(f).length) e.patch(f);
  }

  // ---------- saving
  get saving(): Saving { void this.#v; return this.#edits?.saving ?? 'saved'; }
  /** "not saved: …", until it is; '' — it is, or is on its way */
  get unsavedWords(): string { const bad = this.#trouble; return !bad ? '' : bad.kind === 'away' ? t('fl.sv.away') : t('fl.sv.refused', { why: bad.words }); }
  /** …and beside it "saving…", "saved" for two seconds — with a run that goes by the scheme from before, for which one it is saved —; '' — nothing to say */
  get savingWords(): string { return this.unsavedWords || (this.saving !== 'saved' ? t('fl.sv.saving') : !this.#saved ? '' : t(this.older ? 'fl.sv.savedNext' : 'fl.sv.saved')); }
  saveNow() { if (this.#edits?.unsent && !this.gone) void this.#edits.save(); }
  /** the page goes to the background: what the service has not said yes to is written down on the device, till it has */
  keep() { if (!this.gone) kept.put(this.id, this.#edits?.pending ?? null); }
  /** …and found when the workflow is opened again: on top of the very scheme it was made on; one another device has changed since is the newer one, and that is said once. (What did come
   *  through — the page went before it heard of it — changes nothing, and nothing is said.) */
  #restore(e: Edits, rev: number) {
    const was = kept.get(this.id), r = this.#row as Record<string, unknown> | null; if (!was) return; kept.put(this.id, null);
    const fields = Object.fromEntries(Object.entries(was.fields).filter(([k, v]) => r?.[k] !== v)) as Fields, more = Object.keys(fields).length > 0, scheme = applyAll(e.graph, was.ops).graph !== e.graph;
    if (was.rev !== rev) { if (scheme || more) toast(t('fl.sv.dropped'), 'info'); return; } if (scheme) e.edit(was.ops); if (more) e.patch(fields);
  }
  get adrift(): boolean { return !this.gone && !!this.#edits?.unsent && !!this.#trouble?.again; }
  /** Everything typed is with the service; throws the words why not. */
  async saved() { const e = this.#edits; if (!e || (await e.flush()) || this.gone) return; throw new OfflineError(this.#trouble?.kind === 'refused' ? this.savingWords : t('fl.sv.first')); }
  #io = {
    put: async (body: { rev: number; graph?: Graph } & Fields): Promise<{ rev: number }> => {
      try { const r = await flowApi.save(this.id, body); this.#scheme.outdate(); this.#trouble = null; this.#heardRow(r); return r; }
      catch (e) { const r = e as Refused, now = r.body?.flow as Flow | undefined; if (r.status === 409 && r.why === 'rev' && now) this.#heardRow(rowOf(now), true); else if (r.status !== 404) this.#trouble = { kind: unheard(e) ? 'away' : 'refused', words: this.words(e), again: !r.status || r.status >= 500 }; throw e; }
    },
    get: async (): Promise<Base> => { const f = await flowApi.one(this.id); if (f.rev >= (this.#edits?.rev ?? 0)) { this.#scheme.outdate(); this.#heardRow(rowOf(f), true); } return f; },
    after: (ms: number, f: () => void) => { const c = setTimeout(f, ms); return () => clearTimeout(c); },
    lost: (l: Lost[], was: Graph) => this.#tell(l, was),
    changed: () => {
      const e = this.#edits; this.#v++; if (!e) return; if (e.gone) return this.#lose(); this.#tidySel();
      if (e.saving === 'saved' && !e.unsent) { this.#trouble = null; this.#told.clear(); kept.put(this.id, null); if (this.#sending) { this.#sending = false; this.#saved = true; if (this.#savedT) clearTimeout(this.#savedT); this.#savedT = setTimeout(() => { this.#saved = false; }, 2000); } }
      else { this.#sending = true; this.#saved = false; }
    },
  };
  #sending = false;
  /** An edit that cannot be done any more after what another device did: said once, by the name the step had. */
  #tell(l: Lost[], was: Graph) {
    const now = this.#edits?.graph;
    for (const x of l) {
      // (an arrow is lost with either of its ends: the step that went away is the one that is not there now)
      const gone = x.why === 'gone' && now ? (stepOf(now, x.step) ? was.steps.find((s) => !stepOf(now, s.id))?.id ?? x.step : x.step) : x.step, key = `${x.why}|${gone}`; if (this.#told.has(key)) continue; this.#told.add(key);
      const s = stepOf(was, gone), step = s ? stepName(s) : ''; if (!step) continue;
      toast(x.why === 'gone' ? t('fl.sv.lostStep', { step }) : x.why === 'circle' ? t('fl.sv.lostArrow', { step }) : x.why === 'many' ? t(was.steps.length >= MAX.steps ? 'fl.no.steps' : 'fl.no.many') : noWords(x.why, was, gone, gone), 'info');
    }
  }

  // ---------- what the service says
  #heard(f: Flow) {
    // (a read that a save or a newer read has overtaken never comes here: `outdate`. So a lower number is a backup that was put back, and what the service has is what there is)
    const e = this.#edits, base = { rev: f.rev, graph: f.graph }; this.#heardRow(rowOf(f), true);
    if (!e || !e.graph !== !f.graph) { this.#edits = new Edits(base, this.#io); if (f.graph) this.#restore(this.#edits, f.rev); } else e.take(base, f.rev < e.rev); this.#v++; this.#tidySel();
  }
  /** `sure` — read now; else the answer of a save, which may be of a moment before a start the page has heard of already */
  #heardRow(r: FlowRow, sure = false) {
    const last = this.#row?.last ?? null, next = r.last; if (next) came.set(next, Date.now());
    const newer = sure || !last || (!!next && (next.n > last.n || (next.n === last.n && next.since >= last.since)));
    // (the run that was on the cards when the page was left has ended meanwhile: "Runs" has it, the cards do not)
    if (sure && this.#left !== null) { if (this.#here === this.#left && !(next?.open && next.n === this.#left)) this.#here = null; this.#left = null; }
    const first = !this.#row; this.#row = newer ? r : { ...r, last, runs: Math.max(r.runs, this.#row!.runs) }; flows.keep(this.#row); this.#settle(); if (first) this.#wares();
  }
  /** what the cards name an engine and a model by, and what the picker offers */
  #wares() { const ws = this.ws; if (!ws) return; if (data.project(ws)?.status === 'running') void data.loadEngines(ws); void data.loadGateCatalog(ws); }
  /** Which run is on the cards, and whether it has to be read; off the screen neither. Everything that changes the answer ends here. */
  #settle() {
    if (!this.held) return; const last = this.#row?.last ?? null;
    // (one the owner has sent away is read all the same: its pill tells how it goes)
    if (!last?.open || last.n !== this.#away) this.#away = null; if (last?.open && this.#away === null) this.#here = last.n; const n = this.#picked ?? this.#here ?? this.#away ?? 0, o = this.#shown.slot.value;
    if (this.#want !== n) { this.#want = n; this.runGone = false; this.#shown.clear(); if (n) void this.#shown.read(); }
    else if (o && last?.n === n && (last.since !== o.run.since || last.state !== o.run.state || last.open !== o.run.open)) void this.#shown.read();
    this.#restep();
  }
  #heardRun(o: RunOpen) {
    clocked(o, Date.now()); const r = this.#row, last = r?.last ?? null;
    // (a start that was skipped has a number of its own, but the open run stays the last one)
    if (r && (!last || o.run.n === last.n || (o.run.n > last.n && (o.run.open || !last.open)))) { this.#row = { ...r, last: o.run, runs: Math.max(r.runs, o.run.n) }; flows.keep(this.#row); }
    this.#settle(); flows.wake();
  }
  #lose() { if (this.#edits) this.#edits.gone = true; this.gone = true; kept.put(this.id, null); }
  /** a read of the run has failed: its clocks stand at what was read. One that counts on would tell of a run that may be over. */
  #stand() { const o = this.#shown.slot.value, last = this.#row?.last; if (o) { came.delete(o.run); for (const s of o.steps) came.delete(s); } if (last) came.delete(last); }

  // ---------- the run that is shown
  /** the scheme is still the one the run that is shown ran with */
  readonly asRun = $derived.by((): boolean => { const a = this.runGraph, b = this.graph; return !!a && !!b && sameScheme(a, b); });
  /** Picked by the owner, and neither the open one nor the one that ended here: that one is on the cards by itself, and to open a step of it changes nothing around it. */
  get past(): boolean { const n = this.#picked, last = this.#row?.last; return n !== null && !(last?.open && last.n === n) && !(n === this.#here && this.asRun); }
  /** the run the place names; null — none, or an edit has taken it off the cards */
  get picked(): number | null { return this.#picked; }
  /** the one the owner picked, else the open one, else the one that ended here */
  readonly run = $derived.by((): Run | null => {
    const n = this.#picked ?? this.#here, o = this.#shown.slot.value, last = this.#row?.last ?? null, list = this.#runs.slot.value; if (n === null) return null;
    return o?.run.n === n ? o.run : last?.n === n ? last : list?.find((r) => r.n === n) ?? null;
  });
  /** the run that goes on, waits, stands or has failed and is not closed — on the cards or not */
  readonly openRun = $derived.by((): Run | null => { const last = this.#row?.last ?? null, o = this.#shown.slot.value; return !last?.open ? null : o?.run.n === last.n && o.run.open ? o.run : last; });
  #openStep(id: string): RunStep | null { const n = this.openRun?.n, o = this.#shown.slot.value; return o && o.run.n === n ? o.steps.find((s) => s.id === id) ?? null : null; }
  /** the step the open run stands at, for the pill */
  get standing(): RunStep | null { return this.#openStep(this.openRun?.step?.id ?? ''); }
  /** The open run has failed and can still be gone on from: a start would close it, and what it has cost is lost. (Not read yet: it can.) */
  get undone(): boolean { const r = this.openRun, o = this.#shown.slot.value; return r?.state === 'failed' && (o?.run.n !== r.n || o.steps.some((s) => s.can.includes('retry'))); }
  /** the scheme the open run goes by, on the cards or not */
  readonly #ran = $derived.by((): Graph | null => { const r = this.openRun, o = this.#shown.slot.value; return r && o?.run.n === r.n && o.graph ? tame(o.graph).graph : null; });
  /** What the run on the cards has otherwise at this step than what stands there: the owner has changed it since the run began (graph.ts `agedAt`). '' — nothing, or no run is on them but on a scheme of its own. */
  aged(id: string): Aged { const a = this.runGraph, b = this.graph; return a && b && this.run && !this.past && this.stepRun(id)?.state !== 'skipped' ? agedAt(a, b, id) : ''; }
  /** The open run goes by the scheme from before the owner's edits: they count for the next one. (What stands in a step that fell and can be repeated counts for this one: "Retry" takes it.) */
  readonly older = $derived.by((): boolean => {
    const a = this.#ran, b = this.graph; if (!a || !b) return false; const takes = (id: string) => { const s = this.#openStep(id); return !!s && (s.state === 'failed' || s.state === 'stopped') && s.can.includes('retry'); };
    return !sameWays(a, b) || b.steps.some((s) => agedAt(a, b, s.id) !== '' && !takes(s.id));
  });
  /** The step of the run on the cards that is told of when the owner has chosen none: the one it stands at; of one that is over — the one it was stopped at, else the last that said something, else the last
   *  it came to. '' — the run is not read yet. */
  readonly teller = $derived.by((): string => {
    const r = this.run, o = this.#shown.slot.value; if (!r || o?.run.n !== r.n) return ''; if (r.step) return r.step.id;
    const been = (this.runGraph?.steps ?? []).flatMap((s) => { const x = o.steps.find((y) => y.id === s.id); return x && x.state !== 'skipped' ? [x] : []; }); return (been.find((x) => x.state === 'stopped') ?? been.filter((x) => x.preview).at(-1) ?? been.at(-1))?.id ?? '';
  });
  /** …and in the list of the steps: one that fell can be repeated while another way of the run still works — it wants the owner, the work does not. */
  get calls(): string { const id = this.teller, r = this.run, o = this.#shown.slot.value; return !id || !r?.open || r.state === 'waiting' ? id : o?.steps.find((s) => (s.state === 'failed' || s.state === 'stopped') && s.can.includes('retry'))?.id ?? id; }
  /** the newest run while none is on the cards: it went when nobody looked, or was sent off them */
  readonly lastRun = $derived.by((): Run | null => (this.run || this.openRun ? null : this.#row?.last ?? null));
  /** the state of a run the owner has shut what was opened for it at */
  #shut = $state('');
  #stateAt(): string { const r = this.run; return r ? `${r.n}|${r.state}|${r.step?.id ?? ''}|${r.since}` : ''; }
  /** Under a finger what a run comes to is opened by itself, as the page of a run on a phone shows it: the question, the fall, the last answer. The step; '' — the run has nothing of the kind to tell, or the
   *  owner has shut it: the next state opens it again, and so does the pill. */
  get opens(): string { const r = this.run; return r && !this.shutNow && (['waiting', 'failed', 'done'].includes(r.state) || (this.past && r.state === 'stopped')) ? this.teller : ''; }
  /** he has shut it, and the run has come to nothing else since */
  get shutNow(): boolean { return !!this.run && this.#shut === this.#stateAt(); }
  shut() { this.#shut = this.#stateAt(); }
  unshut() { this.#shut = ''; }
  /** the reading of it: its words when it failed */
  get shown(): Slot<RunOpen> { return this.#shown.slot; }
  stepRun(id: string): RunStep | null { const n = this.#picked ?? this.#here, o = this.#shown.slot.value; return n !== null && o?.run.n === n ? o.steps.find((s) => s.id === id) ?? null : null; }
  /** The chat of a step in the run that is shown, while the app can open it. '' — there is none; it was deleted; its workspace does not run or is gone, and with it no chat is in the tree: a press
   *  would lead to an empty page. (One at work may be so new that the tree does not have it yet.) */
  chat(id: string): string {
    const rs = this.stepRun(id), c = rs?.chat ?? '', ws = this.ws; if (!rs || !c || rs.why === 'lost') return ''; if (!data.ws || data.infoOf({ project: ws, kind: 'session', id: c })) return c;
    return !wsGone(ws) && !wsDown(ws) && (rs.state === 'working' || rs.state === 'waiting') ? c : '';
  }
  /** What a step shows in the run that is shown, in ready words. The same object while nothing of it has changed: a tick of the clock redraws the cards that work
   *  alone. Of a run that is known by the list alone nothing is said until it is read: every step would be "not reached" for that moment. */
  look(id: string): Look {
    const s = stepOf(this.drawn ?? NOTHING, id) ?? stepOf(this.runGraph ?? NOTHING, id) ?? { id, kind: '' };
    const run = this.run, read = run !== null && this.#shown.slot.value?.run.n === run.n, look = lookOf(s, this.stepRun(id), read ? run : null, this), text = JSON.stringify(look), was = this.#looks.get(id); if (was?.text === text) return was.look; this.#looks.set(id, { text, look }); return look;
  }
  /** a step that is shown works, or the run the pill alone tells of: the clock runs every second */
  get counts(): boolean { const o = this.#shown.slot.value; return !!o && o.run.n === (this.#picked ?? this.#here ?? this.#away) && o.steps.some((s) => s.state === 'working'); }
  get runs(): Slot<Run[]> { return this.#runs.slot; }
  /** the long texts of the step watched last */
  get opened(): Slot<StepOpen> { return this.#step.slot; }

  get held(): boolean { return this.#scheme.held; }
  /** the workflow is on the screen */
  watch(): () => void {
    return untrack(() => {
      if (!this.held) this.follow = true; const drop = this.#scheme.hold(); flows.need(); flows.wake(); void logic.load(); this.#wares();
      return () => { drop(); if (!this.held) { const last = this.#row?.last; this.#left = last?.open && this.#here === last.n ? last.n : null; } };
    });
  }
  // ---------- the web address
  #hooked = async (ask: () => Promise<Flow>): Promise<void> => { await this.saved(); const f = await ask(); this.#scheme.put(f); this.#heard(f); };
  /** A new address: whoever has the old one starts nothing any more. */
  newHook(): Promise<void> { return this.#hooked(() => flowApi.hook(this.id)); }
  /** a key for the signatures, told this once; or none any more */
  async signHook(): Promise<string> { let key = ''; await this.#hooked(async () => { const r = await flowApi.hookKey(this.id); key = r.signing_key; return r.flow; }); return key; }
  freeHook(): Promise<void> { return this.#hooked(() => flowApi.hookFree(this.id)); }
  /** the long texts of a step in a round before the present one */
  round(id: string, lap: string): Promise<StepOpen> { return flowApi.step(this.id, this.#want, id, lap); }

  /** the list of runs is on the screen, `limit` of them */
  watchRuns(limit = 100): () => void { return untrack(() => { this.#limits.push(limit); const drop = this.#runs.hold(); return () => { this.#limits.splice(this.#limits.indexOf(limit), 1); drop(); }; }); }
  /** a step is open: what it received, its whole answer */
  watchStep(id: string): () => void { return untrack(() => { if (this.#stepId !== id) { this.#stepId = id; this.#stepAs = ''; this.#step.clear(); } this.#steps++; this.#restep(); let on = true; return () => { if (on) { on = false; this.#steps--; } }; }); }
  /** the long texts are read only when the step has something new; one the run has not come to has none */
  #restep() {
    if (!this.#steps || !this.#stepId) return; const s = this.stepRun(this.#stepId), as = s ? `${this.#want}|${s.state}|${s.since}|${s.lap ?? ''}|${s.attempt}|${s.preview}` : ''; if (as === this.#stepAs) return;
    if (!as || as.split('|')[0] !== this.#stepAs.split('|')[0]) this.#step.clear(); this.#stepAs = as; if (as) void this.#step.read();
  }
  /** the run the place names (nav); null — none */
  pick(n: number | null) { if (this.#picked === n) return; this.#picked = n; if (n !== null && n === this.#away) this.#away = null; this.runGone = false; this.#settle(); }
  /** "To the scheme": the run leaves the cards, an open one too — while it waits for days the scheme is seen at rest and has its "+" again. Its pill
  stays. */
  hide() { const last = this.#row?.last, n = this.#here; if (n === null) return; if (last?.open && last.n === n) this.#away = n; if (this.#picked === n) this.#picked = null; this.#here = null; this.#settle(); }
  /** …and the pill, an answer, a start bring it back */
  bring() { this.follow = true; if (this.#away === null) return; this.#away = null; this.#settle(); }
  /** A run that is over leaves the cards: at an edit and an undo — the scheme is another one now —, and when the workflow is left for the list. An open one stays: the edit is of the next run. */
  clear() { const last = this.#row?.last, n = this.#here; if (n !== null && !(last?.open && last.n === n)) { if (this.#picked === n && !this.past) this.#picked = null; this.#here = null; this.#settle(); } }

  get busy(): '' | 'start' | 'stop' { return this.#busy; }
  /** the last refusal and the step it was about, '' — the run itself; null at the next press */
  get said(): { words: string; step: string } | null { return this.#said; }
  unsay() { this.#said = null; }
  /** the step whose answer from a card is on its way */
  get answering(): string { return this.#answering; }
  /** Saves what is not saved, then starts. The same key goes with every try, so a lost answer is not a second run. ("Stop" comes to the place of the button: a double press asks nothing.) */
  async start(): Promise<boolean> {
    if (this.#busy || this.gone) return false; this.#busy = 'start'; this.#said = null; holdPresses();
    try { await this.saved(); const key = randomKey(); this.took(await insist(() => flowApi.start(this.id, key))); return true; }
    catch (e) {
      const r = e as Refused, list = r.why === 'problems' && Array.isArray(r.body?.problems) ? (r.body!.problems as Problem[]) : null; if (list && this.#row) this.#row = { ...this.#row, problems: list };
      this.#said = { words: this.words(e), step: '' }; if (r.status === 409) void this.#scheme.read(); return false;
    } finally { this.#busy = ''; holdPresses(); }
  }
  /** "Stop" and "Close the run": the one route. */
  async stop(n: number): Promise<void> {
    if (this.#busy) return; this.#busy = 'stop'; this.#said = null;
    try { this.took(await insist(() => flowApi.stop(this.id, n))); } catch (e) { this.#said = { words: this.words(e), step: '' }; } finally { this.#busy = ''; }
  }
  /** What the service answered to a start, a stop or an answer: taken at once. The owner has just said "go on": the view goes with the run, and no card is chosen any
   *  more — a frame and a bin over one of them would say something of the run that is not so. */
  took(o: RunOpen) { this.#said = null; this.#take(o); this.follow = true; this.sel = null; }
  /** …to an answer that came too late: what there is now is shown, and the owner stays where he looks. */
  late(o: RunOpen) { this.#said = null; this.#take(o); }
  #take(o: RunOpen) {
    this.#scheme.outdate(); this.#runs.outdate(); if (o.run.open) { this.#away = null; this.#here = o.run.n; }
    if ((this.#picked ?? this.#here) === o.run.n) { this.#want = o.run.n; this.runGone = false; this.#shown.put(o); }
    this.#heardRun(o); if (this.#runs.held) void this.#runs.read();
  }
  /** The buttons on a card itself. */
  async answer(id: string, what: string, usd?: number): Promise<void> {
    const run = this.run, s = this.stepRun(id); if (!run || !s || this.#answering) return; this.#answering = id; this.#said = null;
    try { const { open, late } = await sendAnswer(this.id, run.n, id, { do: what, since: s.since, ...(usd === undefined ? {} : { usd }) }); if (late) { this.late(open); this.#said = { words: t('fl.r.late'), step: id }; } else this.took(open); }
    catch (e) { this.#said = { words: this.words(e), step: id }; } finally { this.#answering = ''; }
  }

  // ---------- called by `flows`
  /** made here a moment ago: it opens without waiting for a read */
  made(f: Flow) { this.#scheme.put(f); this.#heard(f); }
  erased() { this.erasedHere = true; this.#lose(); }
  frame(rev: number, run: number | null) {
    if (rev === 0) return this.#lose(); if (!this.held) return;
    this.#edits?.frame(rev);
    // (nothing of the scheme has changed: something was heard of the events its start waits for)
    if (run === null) { if (rev === this.#edits?.rev && this.#row?.start.heard) void this.#scheme.read(); return; }
    if (this.#runs.held) void this.#runs.read();
    // the run on the cards — or one nobody here knows of: it has just begun, or was skipped; the record says which, and when the next one comes
    if (run === this.#want) void this.#shown.read(); else if (run >= (this.#row?.last?.n ?? 0)) void this.#scheme.read();
  }
  /** everything that is shown is read again: the hub came back, "retry" */
  again() { this.saveNow(); if (!this.held) return; void this.#scheme.read(); if (this.#want) void this.#shown.read(); if (this.#runs.held) void this.#runs.read(); if (this.#steps && this.#stepAs) void this.#step.read(); }
  recount() { if (this.held) void this.#scheme.read(); }
  poll(now: number, hub: boolean) {
    if (now - this.#scheme.asked >= (hub ? 60_000 : 10_000)) { void this.#scheme.read(); this.#wares(); }
    if (!hub && this.#want && (this.run ?? this.openRun)?.open && now - this.#shown.asked >= 5_000) void this.#shown.read();
    if (!hub && this.#runs.held && now - this.#runs.asked >= 10_000) void this.#runs.read();
  }
}

export const flows = new Flows();
saveBeforeRetry((id) => flows.open(id).saved());
hubTaps.add((m) => flows.frame(m));
if (typeof window !== 'undefined') {
  const save = () => flows.saveAll(), leave = () => { flows.saveAll(); flows.keepAll(); };
  window.addEventListener('online', save); window.addEventListener('pagehide', leave); document.addEventListener('visibilitychange', () => { if (document.visibilityState === 'hidden') leave(); else flows.wake(); });
  // (a page reloaded a moment after the last key: the save leaves before the page does; without a connection it cannot, and the owner is asked)
  window.addEventListener('beforeunload', (e) => { save(); if (flows.adrift) { e.preventDefault(); e.returnValue = ''; } });
}
