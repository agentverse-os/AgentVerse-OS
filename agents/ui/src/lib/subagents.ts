// What a conversation starts beside itself: its subagents, the commands it left running in the background and the engine's other
// background tasks — read from the feed's events and from the conversation's list of running tasks, and from nothing else. One reading
// serves the feed (the group of a turn, a command's line), a subagent's own feed, the shelf over the composer and the tree: they never
// disagree on how a subagent stands.
//
// What the engine really sends was measured on Claude Code 2.1.337: an `Agent` call is launched async — its result comes at once ("Async
// agent launched…"), the turn of the main agent ends, and the subagent's life goes on in `task` events (`task_started` … `task_updated` /
// `task_notification`), its messages in events with `parent_tool_use_id`. A subagent's own commands are tasks too (`owned_by_subagent`).
// Another engine, or another version, may still answer a spawn call with the subagent's last word: both read here.
import type { SessionEvent, TaskInfo } from './api';

export type WorkState = 'working' | 'done' | 'failed' | 'stopped' | 'lost';
/** What is known of the conversation beside its events: is its process alive, is a turn running, and what the adapter names as
 *  running (`null` — not known: the events alone are believed) with the journal's last event that list was read at (`tasksSeq`). The
 *  list says a task is gone only when it was read after the task began: the conversation's record is read now and then, not at every
 *  event, and a list from before a start does not name what started since. (By the journal's numbers, not by the clock: the events
 *  carry the adapter's time, the page has its own.) */
export interface WorkCtx { alive: boolean; working: boolean; tasks: TaskInfo[] | null | undefined; tasksSeq: number }
export interface Res { text: string; error: boolean; seq: number; ts: number; meta: Record<string, any> | null }
export interface Sub {
  /** the spawn call's id — the subagent's name everywhere in the app */
  id: string; seq: number; ts: number;
  /** the subagent that started it (`null` — the main agent) */
  parent: string | null;
  name: string; kind: string; prompt: string;
  /** the task as the page has it is only its start: a long one comes cut in the light form of the feed (agentd `lite`) */
  promptCut: boolean;
  taskId: string | null; state: WorkState;
  startTs: number; endTs: number | null;
  /** how long it ran, ms — `null` while it runs and when its end is not known: a time not known is not guessed */
  ms: number | null;
  tokens: number | null; tools: number; model: string;
  /** what it is at, while it works */
  now: string;
  /** its last word (done), or why it fell */
  result: string;
  /** its own feed: the events it wrote */
  events: SessionEvent[];
  canStop: boolean;
}
export interface Bg {
  id: string; seq: number; ts: number; parent: string | null; command: string;
  taskId: string | null; state: WorkState; startTs: number; endTs: number | null; ms: number | null;
  /** where the whole output is written, as the engine named it */
  output: string; canStop: boolean;
}
/** A background task of the engine nothing in the loaded feed stands for (a workflow, a monitor, a call older than the page): running ones only. */
export interface Other { taskId: string; seq: number; type: string; name: string; startTs: number }
export interface Work {
  subs: Map<string, Sub>; bgs: Map<string, Bg>;
  /** the first spawn call of a group → the calls of the group, in order */
  groups: Map<string, string[]>;
  /** a spawn call → the first call of its group */
  lead: Map<string, string>;
  others: Other[];
  /** the tasks the feed draws no line of their own for: a subagent's own commands, what a group or a command's line already says */
  hidden: Set<string>;
  results: Map<string, Res>;
}

const SPAWN = new Set(['Agent', 'Task']);
/** The call a subagent hands its report back with (Claude Code 2.1.3xx: `SubagentHandback {message}`): its last word, not a step of
 *  its work. The engine then says of the report only where it went — in the notification's summary and in the result of the spawn
 *  call ("This agent's report was delivered to you as a message from …") —, which is no word of the subagent's and is never shown. */
const HANDBACK = 'SubagentHandback';
const pointsElsewhere = (s: string | undefined): boolean => !!s && /^\s*This agent's report was delivered to you as a message/.test(s);
/** A call that starts a subagent: Claude Code's `Agent` (`Task` before it), told by its prompt. */
export const isSpawn = (name: unknown, input: any): boolean => typeof name === 'string' && SPAWN.has(name) && typeof input?.prompt === 'string';
const TERMINAL = new Set(['completed', 'failed', 'killed', 'stopped', 'cancelled', 'error']);
const outcome = (status: string): WorkState => (status === 'completed' ? 'done' : status === 'failed' || status === 'error' ? 'failed' : 'stopped');
const CLOSERS = new Set(['user', 'result', 'permission_request', 'exit', 'interrupt', 'error', 'history_truncated', 'forked']);

function plain(content: any): string {
  if (typeof content === 'string') return content;
  if (Array.isArray(content)) return content.map((b: any) => (b?.type === 'text' ? String(b.text ?? '') : b?.type === 'tool_result' ? plain(b.content) : '')).join('\n');
  return content ? JSON.stringify(content) : '';
}
const str = (v: unknown): string => (typeof v === 'string' ? v : '');
const num = (v: unknown): number | null => (typeof v === 'number' && Number.isFinite(v) && v >= 0 ? v : null);
const firstLine = (s: string, max = 200): string => { const l = s.trim().split('\n').find(x => x.trim()) ?? ''; const c = [...l.trim()]; return c.length > max ? `${c.slice(0, max).join('')}…` : c.join(''); };
/** What the request of an assistant's message held, all told — as the engine counts a subagent's tokens. */
function tokensOf(usage: any): number | null {
  if (!usage || typeof usage !== 'object') return null;
  const n = (num(usage.input_tokens) ?? 0) + (num(usage.cache_read_input_tokens) ?? 0) + (num(usage.cache_creation_input_tokens) ?? 0) + (num(usage.output_tokens) ?? 0);
  return n > 0 ? n : null;
}
interface End { state: WorkState; ts: number; seq: number; tokens: number | null; tools: number | null; ms: number | null; summary: string; report: boolean; output: string;
  /** what it brought, as the engine's note of its end gives it (`<task-notification>` … `<result>`) */
  result: string }
/** The engine's note of a task's end that comes as a message of the conversation (`<task-notification>`): a conversation read from
 *  the provider's journal — one that ran in the terminal — has it in place of the `task` events, which only the adapter's own
 *  process tells. Its task, its call, how it ended and what it brought. */
function noteOf(e: SessionEvent): { id: string; call: string; status: string; result: string; output: string; tokens: number | null; tools: number | null; ms: number | null } | null {
  const text = ((e.content ?? []) as any[]).filter(b => b?.type === 'text').map(b => String(b.text ?? '')).join('\n');
  if (!/^\s*<task-notification>/.test(text)) return null;
  const tag = (n: string) => text.match(new RegExp(`<${n}>([\\s\\S]*?)<\\/${n}>`))?.[1]?.trim() ?? '';
  const n = (v: string) => (v && Number.isFinite(Number(v)) && Number(v) >= 0 ? Number(v) : null);
  const id = tag('task-id') || tag('task_id'); if (!id) return null;
  return { id, call: tag('tool-use-id') || tag('tool_use_id'), status: tag('status'), result: tag('result') || tag('output'), output: tag('output-file') || tag('output_file'), tokens: n(tag('total_tokens')), tools: n(tag('tool_uses')), ms: n(tag('duration_ms')) };
}

/** Read what the conversation started beside itself. `say` — a call in the feed's words (the tool's label and what it is called with). */
export function readWork(events: SessionEvent[], ctx: WorkCtx, say: (name: string, input: any) => string): Work {
  const subs = new Map<string, Sub>(), bgs = new Map<string, Bg>();
  const groups = new Map<string, string[]>(), lead = new Map<string, string>();
  // every call → who made it (`null` — the main agent), and the calls that may turn out to be a background command
  const calls = new Map<string, string | null>(); const bash = new Map<string, { b: any; e: SessionEvent; p: string | null }>();
  const results = new Map<string, Res>();
  const started = new Map<string, SessionEvent>(), ended = new Map<string, End>(), byTool = new Map<string, string>(), seen = new Map<string, SessionEvent>();
  const kids = new Map<string, SessionEvent[]>();
  const open = new Map<string | null, string[] | null>();
  let restart = 0; const stops: number[] = [], turns: number[] = [];
  const kid = (p: string, e: SessionEvent) => { const l = kids.get(p); if (l) l.push(e); else kids.set(p, [e]); };
  for (const e of events) {
    const p = typeof e.parent_tool_use_id === 'string' && e.parent_tool_use_id ? e.parent_tool_use_id : null;
    if (e.kind === 'assistant') {
      if (p) kid(p, e);
      for (const b of (e.content ?? []) as any[]) {
        if (b?.type === 'text') { if (String(b.text ?? '').trim()) open.set(p, null); continue; }
        if (b?.type !== 'tool_use' || typeof b.id !== 'string') continue;
        calls.set(b.id, p);
        if (isSpawn(b.name, b.input)) {
          subs.set(b.id, { id: b.id, seq: e.seq, ts: e.ts, parent: p, name: str(b.input.description).trim() || str(b.input.subagent_type).trim(), kind: str(b.input.subagent_type), prompt: str(b.input.prompt), promptCut: Array.isArray(b.truncated_fields) && b.truncated_fields.includes('prompt'), taskId: null, state: 'lost', startTs: e.ts, endTs: null, ms: null, tokens: null, tools: 0, model: '', now: '', result: '', events: [], canStop: false });
          let g = open.get(p); if (!g) { g = []; open.set(p, g); groups.set(b.id, g); }
          g.push(b.id); lead.set(b.id, g[0]);
        } else {
          open.set(p, null);
          if (b.name === 'Bash') bash.set(b.id, { b, e, p });
        }
      }
    } else if (e.kind === 'tool_result') {
      if (p) kid(p, e);
      for (const b of (e.content ?? []) as any[]) if (b?.type === 'tool_result' && typeof b.tool_use_id === 'string') results.set(b.tool_use_id, { text: plain(b.content), error: !!b.is_error, seq: e.seq, ts: e.ts, meta: e.result_meta && typeof e.result_meta === 'object' ? e.result_meta : null });
    } else if (e.kind === 'task') {
      const tid = str(e.task_id); if (!tid) continue;
      if (!seen.has(tid)) seen.set(tid, e);
      const call = str(e.tool_use_id) || str(e.patch?.tool_use_id);
      if (call && !byTool.has(call)) byTool.set(call, tid);
      if (e.subtype === 'task_started') { started.set(tid, e); continue; }
      const status = str(e.status) || str(e.patch?.status);
      if (e.subtype !== 'task_notification' && !TERMINAL.has(status)) continue;
      const state = outcome(status || 'completed');
      const was = ended.get(tid);
      // the first terminal status stands (a stop asked of what was already over says `killed` after `completed`); a later frame of the
      // same outcome only adds what the first did not carry — the notification after the update brings the tokens and the last word
      if (!was) ended.set(tid, { state, ts: num(e.end_time) ?? num(e.patch?.end_time) ?? e.ts, seq: e.seq, tokens: num(e.usage?.total_tokens), tools: num(e.usage?.tool_uses), ms: num(e.usage?.duration_ms) ?? num(e.duration_ms), summary: str(e.summary), report: e.summary_is_report === true, output: str(e.output_file), result: '' });
      else if (was.state === state) { was.tokens ??= num(e.usage?.total_tokens); was.tools ??= num(e.usage?.tool_uses); was.ms ??= num(e.usage?.duration_ms) ?? num(e.duration_ms); if (!was.summary) { was.summary = str(e.summary); was.report = e.summary_is_report === true; } if (!was.output) was.output = str(e.output_file); }
    } else if (!p) {
      // the engine's note of a task's end, as a message: the end of a task no `task` event told of, and what it brought
      const note = e.kind === 'user' ? noteOf(e) : null;
      if (note) {
        if (!seen.has(note.id)) seen.set(note.id, { seq: e.seq, ts: e.ts, kind: 'task', task_id: note.id, tool_use_id: note.call || null } as SessionEvent);
        if (note.call && !byTool.has(note.call)) byTool.set(note.call, note.id);
        const was = ended.get(note.id);
        if (!was) ended.set(note.id, { state: outcome(note.status || 'completed'), ts: e.ts, seq: e.seq, tokens: note.tokens, tools: note.tools, ms: note.ms, summary: '', report: false, output: note.output, result: note.result });
        else { was.result ||= note.result; was.tokens ??= note.tokens; was.tools ??= note.tools; was.ms ??= note.ms; if (!was.output) was.output = note.output; }
      }
      // (…and a change of the chat's engine: what ran beside the chat went with the process of the engine it left)
      if (e.kind === 'exit' || (e.kind === 'system' && (e.subtype === 'agentd_restart' || e.subtype === 'engine_switched'))) restart = e.seq;
      else if (e.kind === 'interrupt') stops.push(e.seq);
      else if (e.kind === 'result') turns.push(e.seq);
      if (CLOSERS.has(e.kind)) open.set(null, null);
    }
  }
  const listed = (taskId: string | null, call: string, since: number) => ctx.tasks == null || ctx.tasksSeq < since || ctx.tasks.some(t => (!!taskId && t.task_id === taskId) || (!!call && t.tool_use_id === call));
  const turnOpen = (seq: number) => ctx.working && !turns.some(s => s > seq);
  const stoppedAfter = (seq: number, until = Infinity) => stops.some(s => s > seq && s < until);

  // the subagents, in the order they were started: one that another subagent started works only while that one does
  for (const s of subs.values()) {
    const r = results.get(s.id); const mine = kids.get(s.id) ?? [];
    s.events = mine;
    s.taskId = byTool.get(s.id) ?? (str(r?.meta?.agent?.agent_id) || null);
    const st = s.taskId ? started.get(s.taskId) : undefined; const end = s.taskId ? ended.get(s.taskId) : undefined;
    // launched and left to work: the call's result is the launch, not the subagent's word
    const launched = !!r && (r.meta?.agent?.async === true || (r.meta?.agent?.async !== false && /^\s*Async agent launched/.test(r.text)));
    s.startTs = st?.ts ?? s.ts;
    let lastText = '', handed = '', lastUsage: number | null = null, model = '', tools = 0, at = '';
    for (const e of mine) {
      if (e.kind !== 'assistant') continue;
      if (typeof e.model === 'string' && !e.model.startsWith('<')) model = e.model;
      lastUsage = tokensOf(e.usage) ?? lastUsage;
      for (const b of (e.content ?? []) as any[]) {
        if (b?.type === 'text' && String(b.text ?? '').trim()) lastText = String(b.text);
        // (the report handed back by a call of its own is the subagent's last word — cut, in the light form of the feed, when long)
        else if (b?.type === 'tool_use' && b.name === HANDBACK) { const m = str(b.input?.message).trim(); if (m) handed = Array.isArray(b.truncated_fields) && b.truncated_fields.includes('message') ? `${m}…` : m; }
        // the last call still without its result is what the subagent is at
        else if (b?.type === 'tool_use') { tools++; if (!results.has(b.id)) at = say(String(b.name ?? ''), b.input); }
      }
    }
    const parentUp = s.parent ? subs.get(s.parent)?.state === 'working' : true;
    if (end) s.state = end.state;
    else if (r && !launched) s.state = r.error ? (stoppedAfter(s.seq, r.seq) ? 'stopped' : 'failed') : 'done';
    // (one left in the background is the adapter's list to vouch for; one its turn waits for — another engine, an older version —
    // works while that turn does)
    else if (ctx.alive && s.seq > restart && parentUp && (launched || (st && st.is_backgrounded !== false) ? (s.parent ? true : listed(s.taskId, s.id, st?.seq ?? r?.seq ?? s.seq)) : turnOpen(s.seq))) s.state = 'working';
    else s.state = !launched && !(st && st.is_backgrounded !== false) && stoppedAfter(s.seq) ? 'stopped' : 'lost';
    s.endTs = end ? end.ts : r && !launched ? r.ts : null;
    s.ms = s.state === 'working' ? null : end?.ms ?? num(r?.meta?.agent?.total_duration_ms) ?? (s.endTs != null ? Math.max(0, s.endTs - s.startTs) : null);
    s.tokens = end?.tokens ?? num(r?.meta?.agent?.total_tokens) ?? lastUsage;
    s.tools = end?.tools ?? num(r?.meta?.agent?.total_tool_use_count) ?? tools;
    s.model = model || str(r?.meta?.agent?.model);
    s.now = s.state === 'working' ? at || firstLine(lastText) : '';
    // what it brought, the nearest to its own words first: the engine's summary when it is the report; what it handed back by a call
    // of its own; its last text; the result of the engine's note; the report the adapter keeps beside the result of its call (a
    // conversation read from the provider's journal has no events of the subagent); the summary; the text of the call's result —
    // which is for the model: it frames the report, or only says where it went
    const said = pointsElsewhere(end?.summary) ? '' : end?.summary ?? '';
    const kept = str(r?.meta?.agent?.report) ? `${str(r?.meta?.agent?.report)}${r?.meta?.agent?.report_cut === true ? '…' : ''}` : '';
    const answered = r && !launched && !pointsElsewhere(r.text) ? r.text : '';
    s.result = s.state === 'done' ? (end?.report && said ? said : handed || lastText || end?.result || kept || said || answered)
      : s.state === 'failed' ? said || end?.result || kept || answered || handed || lastText : '';
    s.canStop = s.state === 'working' && !!s.taskId && ctx.alive;
  }

  // a command left in the background: asked for as one, or said to be one by its result. (After the subagents: one a subagent
  // started works only while that subagent does.)
  for (const [id, { b, e, p }] of bash) {
    const r = results.get(id);
    if (b.input?.run_in_background !== true && !r?.meta?.bg) continue;
    const taskId = byTool.get(id) ?? (str(r?.meta?.bg?.task_id) || r?.text.match(/background with ID: ([\w-]+)/)?.[1] || null);
    const st = taskId ? started.get(taskId) : undefined; const end = taskId ? ended.get(taskId) : undefined;
    const startTs = st?.ts ?? e.ts;
    const parentUp = p ? subs.get(p)?.state === 'working' : true;
    let state: WorkState;
    if (end) state = end.state;
    else if (r?.error) state = 'failed';
    else if (ctx.alive && e.seq > restart && parentUp && (r || st ? (p ? true : listed(taskId, id, st?.seq ?? r?.seq ?? e.seq)) : turnOpen(e.seq))) state = 'working';
    else state = !r && !st && stoppedAfter(e.seq) ? 'stopped' : 'lost';
    const endTs = end ? end.ts : state === 'failed' && r ? r.ts : null;
    bgs.set(id, { id, seq: e.seq, ts: e.ts, parent: p, command: str(b.input?.command), taskId, state, startTs, endTs, ms: state === 'working' ? null : end?.ms ?? (endTs != null ? Math.max(0, endTs - startTs) : null),
      output: end?.output || str(r?.meta?.bg?.output_file) || r?.text.match(/written to: (\S+?)\.(\s|$)/)?.[1] || '', canStop: state === 'working' && !!taskId && ctx.alive });
  }

  // what the feed draws no line of its own for, and the running tasks nothing above stands for
  const owned = new Map<string, string>(); for (const [call, tid] of byTool) if (subs.has(call) || bgs.has(call)) owned.set(tid, call);
  const hidden = new Set<string>(); const others: Other[] = [];
  for (const [tid, e] of seen) {
    const call = str(e.tool_use_id);
    const first = started.get(tid) ?? e;
    const nested = first.owned_by_subagent === true || e.owned_by_subagent === true || !!str(first.parent_task_id) || (!!call && typeof calls.get(call) === 'string');
    const quiet = first.is_backgrounded === false || first.ambient === true || first.skip_transcript === true;
    if (nested || quiet || owned.has(tid)) { hidden.add(tid); continue; }
    const st = started.get(tid);
    if (st && !ended.has(tid) && ctx.alive && st.seq > restart && listed(tid, call, st.seq)) others.push({ taskId: tid, seq: st.seq, type: str(st.task_type), name: str(st.description) || str(st.workflow_name) || str(st.task_type) || tid, startTs: st.ts });
  }
  return { subs, bgs, groups, lead, others, hidden, results };
}

// ---------- the group of a turn ----------
export const STATE_ORDER: WorkState[] = ['working', 'done', 'failed', 'lost', 'stopped'];
export interface GroupSum { n: number; counts: Record<WorkState, number>; allDone: boolean; live: boolean; since: number | null; ms: number | null; tokens: number | null }
/** A group in numbers. The time: while one works — since the earliest of the working ones started; all over — the longest; an end not
 *  known — no time at all. The tokens are the subagents' own, the main agent's are not in them. */
export function sumGroup(list: Sub[]): GroupSum {
  const counts: Record<WorkState, number> = { working: 0, done: 0, failed: 0, lost: 0, stopped: 0 };
  for (const s of list) counts[s.state]++;
  const working = list.filter(s => s.state === 'working');
  const known = list.every(s => s.ms != null);
  const tok = list.reduce<number | null>((k, s) => (s.tokens == null ? k : (k ?? 0) + s.tokens), null);
  return { n: list.length, counts, allDone: counts.done === list.length, live: working.length > 0, since: working.length ? Math.min(...working.map(s => s.startTs)) : null,
    ms: working.length || !known || !list.length ? null : Math.max(...list.map(s => s.ms as number)), tokens: tok };
}

// ---------- the shelf over the composer ----------
export interface ShelfItem { key: string; kind: 'agent' | 'command' | 'task'; state: WorkState; name: string; now: string; startTs: number; ms: number | null; taskId: string | null; canStop: boolean; seq: number; sub?: Sub; bg?: Bg; type?: string }
const RANK: Record<WorkState, number> = { failed: 0, lost: 1, working: 2, done: 3, stopped: 4 };
/** All that works beside the conversation right now: the subagents of every group not yet over (the one that fell stays in sight while
 *  the others work), the commands left running, the engine's other tasks. What went wrong first, then what works, then what is done. */
export function shelfOf(w: Work): ShelfItem[] {
  const out: ShelfItem[] = [];
  for (const ids of w.groups.values()) {
    const list = ids.map(i => w.subs.get(i)).filter((s): s is Sub => !!s && !s.parent);
    if (!list.some(s => s.state === 'working')) continue;
    for (const s of list) out.push({ key: `a:${s.id}`, kind: 'agent', state: s.state, name: s.name, now: s.state === 'working' ? s.now : s.state === 'done' || s.state === 'failed' ? firstLine(s.result) : '', startTs: s.startTs, ms: s.ms, taskId: s.taskId, canStop: s.canStop, seq: s.seq, sub: s });
  }
  for (const b of w.bgs.values()) if (!b.parent && b.state === 'working') out.push({ key: `c:${b.id}`, kind: 'command', state: b.state, name: b.command, now: '', startTs: b.startTs, ms: b.ms, taskId: b.taskId, canStop: b.canStop, seq: b.seq, bg: b });
  for (const o of w.others) out.push({ key: `t:${o.taskId}`, kind: o.type === 'local_agent' || o.type === 'agent' ? 'agent' : o.type === 'local_bash' ? 'command' : 'task', state: 'working', name: o.name, now: '', startTs: o.startTs, ms: null, taskId: o.taskId, canStop: true, seq: o.seq, type: o.type });
  // (within one state: the subagents, then the commands, then the rest — each in the order it was started)
  const ORDER = { agent: 0, command: 1, task: 2 } as const;
  return out.sort((a, b) => RANK[a.state] - RANK[b.state] || ORDER[a.kind] - ORDER[b.kind] || a.seq - b.seq);
}

// ---------- a subagent's own feed ----------
export interface Call { id: string; name: string; input: any; result: Res | null; block: any; seq: number }
export type Step = { type: 'text'; key: string; text: string; seq: number } | { type: 'run'; key: string; calls: Call[]; live: boolean } | { type: 'spawn'; key: string; ids: string[] } | { type: 'bg'; key: string; id: string };
/** A subagent's events as its feed draws them: its words, its calls folded into runs — a run is the calls between two things said —,
 *  the subagents and the background commands it started itself. */
export function stepsOf(s: Sub, w: Work): Step[] {
  const out: Step[] = []; let run: Call[] | null = null;
  const close = () => { if (run) { const calls = run; out.push({ type: 'run', key: `r:${calls[0].id}`, calls, live: s.state === 'working' && calls.some(c => !c.result) }); run = null; } };
  for (const e of s.events) {
    if (e.kind !== 'assistant') continue;
    const bl = (e.content ?? []) as any[];
    for (let k = 0; k < bl.length; k++) {
      const b = bl[k];
      if (b?.type === 'text' && String(b.text ?? '').trim()) { close(); out.push({ type: 'text', key: `t:${e.seq}:${k}`, text: String(b.text), seq: e.seq }); }
      else if (b?.type === 'tool_use' && typeof b.id === 'string') {
        if (b.name === HANDBACK) continue;   // its last word: the feed ends with it ("Result")
        if (w.subs.has(b.id)) { close(); if (w.lead.get(b.id) === b.id) out.push({ type: 'spawn', key: `s:${b.id}`, ids: w.groups.get(b.id) ?? [b.id] }); }
        else if (w.bgs.has(b.id)) { close(); out.push({ type: 'bg', key: `b:${b.id}`, id: b.id }); }
        else (run ??= []).push({ id: b.id, name: String(b.name ?? ''), input: b.input, result: w.results.get(b.id) ?? null, block: b, seq: e.seq });
      }
    }
  }
  close();
  return out;
}

// ---------- a run in words ----------
export type RunKind = 'read' | 'search' | 'edit' | 'cmd' | 'tool';
const RUN_KIND: Record<string, RunKind> = { Read: 'read', NotebookRead: 'read', Grep: 'search', Glob: 'search', WebSearch: 'search', Edit: 'edit', MultiEdit: 'edit', Write: 'edit', NotebookEdit: 'edit', Bash: 'cmd' };
/** What kind of work a run was, in the order it was first done, with how much of each: files are counted once each (reading one file in
 *  three pieces is one file read), the rest by the call. */
export function runKinds(calls: { name: string; input: any }[]): { kind: RunKind; n: number }[] {
  const seen = new Map<RunKind, Set<string>>();
  for (const c of calls) {
    const k = RUN_KIND[c.name] ?? 'tool';
    let set = seen.get(k); if (!set) { set = new Set(); seen.set(k, set); }
    const file = k === 'read' || k === 'edit' ? str(c.input?.file_path) || str(c.input?.notebook_path) || str(c.input?.path) : '';
    set.add(file || `#${set.size}`);
  }
  return [...seen].map(([kind, set]) => ({ kind, n: set.size }));
}

// ---------- numbers ----------
/** `0:42`, `12:05`, `1:02:03` — a clock that runs. */
export function clock(ms: number): string {
  const s = Math.max(0, Math.floor(ms / 1000)); const h = Math.floor(s / 3600), m = Math.floor((s % 3600) / 60), r = s % 60;
  return h ? `${h}:${String(m).padStart(2, '0')}:${String(r).padStart(2, '0')}` : `${m}:${String(r).padStart(2, '0')}`;
}
/** `850`, `9.4k`, `35.6k`, `1.2M`. */
export function tok(n: number): string {
  if (n >= 1e6) return `${(n / 1e6).toFixed(1).replace(/\.0$/, '')}M`;
  if (n >= 1000) return `${(n / 1000).toFixed(1).replace(/\.0$/, '')}k`;
  return String(Math.round(n));
}
/** A time that is over, in its parts: the words are the app's (i18n). */
export function span(ms: number): { h: number; m: number; s: number } { const t = Math.max(0, Math.round(ms / 1000)); return { h: Math.floor(t / 3600), m: Math.floor((t % 3600) / 60), s: t % 60 }; }
