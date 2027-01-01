// What the workflows say: the states, the reasons, the sums, the times and the schedules in the owner's words. A code of the service never reaches a component:
// it gets a `Look` or a sentence. A code this build does not know is said by the service's own words, and without them the state alone.
//
// The words of the page come with this module: added to the dictionaries before anything is drawn.
import { addMessages, fmt, t, tn } from '../i18n';
import words from '../i18n/lazy/flows';
import { data, engineTitle, money } from '../state.svelte';
import { notify } from '../notify.svelte';
import { clock } from '../talks';
import * as when from '../when';
import { cronWords, type Clock } from '../when';
import { CODES, hearProblems, kindWord, needWords, oneLine, stepName, undecided, usd, withError, type FlowRow, type Heard, type Heard_, type Problem, type Run, type RunStep } from '../flowsLite';
import { hangs, into, isBack, out, partedAt, stepOf, wayOf, type Arrow, type Exit, type Graph, type Step, type Why } from './graph';
import { flows, type AddAt, type OpenFlow } from './open.svelte';
addMessages(words);

export type Tone = 'rest' | 'queue' | 'work' | 'wait' | 'pause' | 'done' | 'fail' | 'stop' | 'skip' | 'far';
/** What a card shows of its step: `line` stands above it, `foot` under its fields (`foots` — whose words those are), `can` — the answers it takes now, `exit` — the way
 *  a condition took. `note` — the owner has changed the step since the run on the cards began: what stands on the card is not what this run does (the foot says it itself where it is at rest). */
export interface Look { tone: Tone; mark: '' | 'spin' | 'check' | 'alert' | 'pause' | 'wait'; line: string; foot: string; foots: '' | 'said' | 'warn' | 'bad'; can: string[]; exit: Exit; note: string; /** its turn in this round of its circle has not come yet: the end it was left by in the one before; `again` — an arrow back has begun it, not the ones that lead to it */ was?: Exit; again?: boolean }
export const REST: Look = { tone: 'rest', mark: '', line: '', foot: '', foots: '', can: [], exit: '', note: '' };

const has = (list: readonly string[], code: string) => list.includes(code);
const join = (...parts: string[]) => parts.filter(Boolean).join(' · ');
const text = (v: unknown): string => (typeof v === 'string' ? v : '');

// ---------- times and sums
/** "42 s", "6 min", "1 h 4 min" — a time that has passed; one that runs is `clock` of talks.ts, 6:07 */
export function span(secs: number): string {
  const s = Math.max(0, Math.floor(secs)); if (s < 60) return t('fl.span.s', { n: s });
  const m = Math.floor(s / 60); return m < 60 ? t('time.min', { n: m }) : m % 60 ? t('fl.span.hm', { h: Math.floor(m / 60), m: m % 60 }) : t('time.h', { n: m / 60 });
}
/** "03:24" today, else "27 Dec 03:24": the moment on this device's wall; what day it is now, the service's clock says */
export function at(ts: number): string { const d = new Date(ts * 1000), time = fmt.time(d); return d.toDateString() === new Date(flows.now * 1000).toDateString() ? time : `${fmt.date(d, { day: 'numeric', month: 'short' })} ${time}`; }
/** the clock the workflows run by: that of their list */
export const theirs: Clock = { get now() { return flows.now; }, get offsets() { return flows.offsets; }, get zone() { return flows.zone ?? ''; } };
/** "today at 03:00", "tomorrow at 03:00", "29 Dec at 03:00" — by the owner's clock, on which the schedules
run */
export const day = (ts: number): string => when.day(ts, theirs);
/** "$0.31", "≈ $0.12", "more than $0.31" — some of it is not in the sum, so it is no "about" —, "the price is not known"; '' — it
cost nothing */
export function cost(x: { cost_usd: number; approx: boolean; unpriced: boolean }): string {
  if (!(x.cost_usd > 0)) return x.unpriced ? t('fl.cost.none') : ''; const sum = money(x.cost_usd); return x.unpriced ? t('fl.cost.some', { sum }) : x.approx ? t('wk.cost.approx', { sum }) : sum;
}
/** the work of a run or a step: a clock while it goes on */
const worked = (x: Run | RunStep): string => { const s = flows.worked(x); return x.state === 'working' ? clock(s) : s >= 1 ? span(s) : ''; };

// ---------- schedules (when.ts has them, for the rooms too)
export { cronWords, readCron, writeCron, type When } from '../when';
/** The next starts by a schedule (unix seconds), counted by the service's own code; null — the module is not up. Asked again once a minute. */
export const nextStarts = (cron: string, n = 3): number[] | null => when.nextStarts(cron, theirs, n);
/** the owner's zone when it is not this device's: its times are said by another clock than the one on the wall; '' — the same */
export const foreignZone = (): string => when.foreignZone(theirs);

// ---------- what a step is, in one look (a card under a finger, the strip, the menus)
/** The icon of a kind (`how` of a start: by hand, by the clock, by an event, by an address). A step that is a bot has his own face where there is room for it (StepIcon.svelte). */
export const iconOf = (s: { kind: string; how?: unknown }): string => (s.kind === 'start' ? (!s.how || s.how === 'manual' ? 'play' : s.how === 'event' ? 'zap' : s.how === 'webhook' ? 'link' : 'clock') : { agent: 'bot', bot: 'chat', condition: 'fork', ask: 'hand', send: 'send' }[s.kind] ?? 'info');
/** who works in a chat and answers: an agent, a bot */
export const speaks = (kind: string): boolean => kind === 'agent' || kind === 'bot';
/** the name of a model as the catalogue of the workspace gives it, else its id without the route */
export function modelName(model: string, ws: string): string { const id = model.replace(/^agentverse-gate\//, ''); return data.gateCatalog[ws]?.find((m) => m.id === id)?.name ?? id; }
/** "Codex · gpt-6.2-sol · high" */
export function engineWords(s: Step, ws: string): string { const e = text(s.engine); return e ? join(engineTitle(e), text(s.model) ? modelName(text(s.model), ws) : '', text(s.effort)) : t('fl.f.engineNone'); }
/** "ask", "autonomous" */
export const modeWord = (mode: unknown): string => (mode === 'auto' ? t('rt.modeAuto') : !mode || mode === 'ask' ? t('rt.modeAsk') : t('fl.f.newer'));
/** where a sending goes; `bad` — nowhere */
export function toWords(s: Step): { words: string; bad: boolean } {
  if (!s.to || s.to === 'phone') return { words: t('fl.f.toPhone'), bad: false }; if (s.to !== 'channel') return { words: t('fl.f.newer'), bad: true };
  if (!s.channel) return { words: t('fl.f.toNone'), bad: true }; const c = notify.channel(text(s.channel)); return c ? { words: c.enabled === false ? t('fl.f.toOff', { name: c.name }) : c.name, bad: c.enabled === false } : { words: notify.loaded ? t('fl.f.toGone') : '…', bad: notify.loaded };
}
/** the bot of a step, when he is there */
export const botIn = (s: Step, ws: string) => flows.bots(ws).find((b) => b.id === s.bot) ?? null;
/** "Pilot · in a chat of its own", of a step that is called after him "bot · in a chat of its own"; `bad` — none is chosen, or he is there no more (while the list
is not read nobody says that) */
export function botWords(s: Step, ws: string): { name: string; words: string; bad: boolean } {
  const b = botIn(s, ws), name = b ? b.name : !s.bot ? t('fl.f.botNone') : data.botsLoaded ? t('fl.f.botGone') : '…'; return { name, words: b ? join(oneLine(s.name) === oneLine(b.name) ? t('fl.k.bot').toLocaleLowerCase() : name, t(s.chat === 'main' ? 'fl.f.chatMain' : 'fl.f.chatOwn')) : name, bad: !b && (!s.bot || data.botsLoaded) };
}
// ---------- starts by an event
export const EVENTS = ['commit', 'file', 'chat', 'trouble', 'feed'] as const;
export const GAPS = [1, 10, 60] as const;
export const gapWords = (n: unknown): string => t(`fl.ev.gap${(GAPS as readonly unknown[]).includes(n) ? n : 10}`);
/** "a new commit"; '' — the word is newer than this page, or none is chosen */
export const eventWord = (on: unknown): string => ((EVENTS as readonly unknown[]).includes(on) ? t(`fl.ev.${on}`) : '');
/** What such a start looks at, in one grey line: "branch main · no more than once in 10 minutes" */
export function watchWords(s: Step, ws: string): string {
  const w = (k: string) => text(s[k]).trim(), gap = t('fl.ev.often', { gap: gapWords(s.gap) });
  switch (s.on) {
    case 'commit': return join(w('branch') ? t('fl.ev.onBranch', { branch: w('branch') }) : t('fl.ev.onOpen'), gap);
    case 'file': return join(w('folder') ? t('fl.ev.inFolder', { folder: w('folder') }) : t('fl.ev.inOwn'), w('names'), gap);
    case 'chat': return join(w('chat') ? chatWord(ws, w('chat')) : t('fl.ev.any'), gap);
    case 'feed': return join(w('event') || t('rt.eventAny'), w('contains') ? `«${w('contains')}»` : '', gap);
    case 'trouble': return gap; default: return '';
  }
}
/** a chat of the workspace by its name */
export function chatWord(ws: string, id: string): string { const s = data.infoOf({ project: ws, kind: 'session', id }) as { label?: string | null; title?: string } | null; return s ? oneLine(s.label, 80) || oneLine(s.title, 80) || t('fl.ev.chat1') : data.ws ? t('fl.ev.chatGone') : '…'; }
/** An event that was heard, short: "commit a1b2c3d in main: Export", "The chat 'Export'", "report.csv
and 2 more" */
export function heardWhat(w: Heard_ | null | undefined): string {
  if (!w) return ''; const s = (k: string) => oneLine(w[k], 160), more = typeof w.more === 'number' ? w.more : 0;
  switch (w.on) {
    case 'commit': return join(t('fl.hd.commit', { commit: s('commit'), branch: s('branch') }) + (s('subject') ? `: ${s('subject')}` : ''), more ? t('fl.hd.more', { n: more }) : '');
    case 'file': { const l = Array.isArray(w.names) ? w.names.filter((x): x is string => typeof x === 'string') : [], rest = l.length - 1 + more; return rest > 0 ? t('fl.hd.files', { name: oneLine(l[0], 80), n: rest }) : oneLine(l[0], 80); }
    case 'chat': return s('title') ? t('fl.hd.chat', { title: s('title') }) : t('fl.ev.chat'); case 'trouble': return s('title'); case 'feed': return [s('kind'), s('subject')].filter(Boolean).join(' · ') + (s('message') ? `: ${s('message')}` : ''); default: return '';
  }
}
/** What the card of the start says of its events: why the last one has started nothing (yet), else what it has started last, else that nothing was heard. `bad` — nothing can be heard now. */
export function heardWords(h: Heard | null | undefined, how: unknown): { words: string; bad: boolean } {
  if (!h) return { words: '', bad: false }; const hook = how === 'webhook'; if (['stopped', 'no_repo', 'no_branch', 'no_dir', 'too_many'].includes(h.look)) return { words: t(`fl.hd.${h.look}`), bad: true };
  if (h.at && ['running', 'waiting', 'often', 'own', 'skipped', 'full'].includes(h.why)) return { words: t(`fl.hd.${hook ? 'hook_' : ''}${h.why}`, { time: at(h.at), next: h.next_at ? at(h.next_at) : '' }), bad: false };
  return h.started_at ? { words: join(t('fl.hd.began', { time: at(h.started_at) }), hook ? '' : heardWhat(h.by)), bad: false } : { words: t(hook ? 'fl.hd.noneHook' : 'fl.hd.none'), bad: false };
}
/** What a run was started with, whole and in the owner's language: `text` — as the service keeps it (its first line is of its own words where `what` says what it was). A web request is its body. (It is drawn as Markdown: a line of its
 *  own is a paragraph there.) */
export function startCame(w: Heard_ | null | undefined, text: string): string {
  if (!w) return text; const s = (k: string) => (typeof w[k] === 'string' ? (w[k] as string) : ''), more = typeof w.more === 'number' && w.more > 0 ? `\n\n${t('fl.hd.more', { n: w.more })}` : '', i = text.indexOf('\n\n');
  switch (w.on) {
    case 'commit': return [`${t('fl.hd.commit', { commit: s('commit'), branch: s('branch') })}${s('author') ? ` · ${s('author')}` : ''}`, s('subject')].filter(Boolean).join('\n\n') + more;
    case 'file': return (Array.isArray(w.names) ? w.names.map((n) => `- ${String(n)}`).join('\n') : '') + more; case 'chat': return [heardWhat(w), i < 0 ? '' : text.slice(i + 2)].filter(Boolean).join('\n\n');
    case 'trouble': return [s('title'), s('line')].filter(Boolean).join('\n\n') + more; default: return text;
  }
}
/** A bot who had nothing to add: his answer is empty. (`why` says so, until the rounds of the circle he closes are used up and it says that.) */
export const isQuiet = (kind: string, r: Pick<RunStep, 'why' | 'preview' | 'exit'> | null | undefined): boolean => !!r && (r.why === 'quiet' || (kind === 'bot' && r.why === 'rounds' && !r.preview && !r.exit));
/** what became of a step in a round that is over, where it did not end well */
export const needOfRound = (b: Pick<RunStep, 'state' | 'why'>): string => (b.state === 'skipped' ? t('fl.l.skipped') : b.state === 'stopped' ? t('fl.l.stopped') : b.state === 'failed' ? (has(CODES.failed, b.why) ? t(`fl.s.${b.why}`) : t('fl.l.failed')) : '');
// ---------- circles
/** The round a step was in: "2"; in a circle inside another one the round of each — "2.1" —, for the count of the inner one begins anew. */
export const roundOf = (rs: Pick<RunStep, 'round' | 'lap'>): string => (rs.lap?.includes('.') ? rs.lap : String(rs.round ?? 1));
/** "round 2": the round of a step whose circle has gone round, or goes round now; '' — there is one
alone */
export const roundWords = (rs: RunStep | null | undefined): string => (rs && ((rs.laps ?? 1) > 1 || roundOf(rs) !== '1' || rs.old) ? t('fl.l.round', { n: roundOf(rs) }) : '');
/** "up to 5 rounds": what the scheme says */
export const upToWords = (a: Arrow): string => tn('fl.ring.upTo', a.max ?? 0, { n: a.max ?? 0 });
/** …and of a run that is shown: "round 2 of 5" */
export const ringWords = (f: OpenFlow, a: Arrow): string => { const c = f.ring(a); return c && c.round > 0 ? t('fl.ring.now', { n: c.round, max: c.max }) : upToWords(a); };
/** Where a circle stands in the run that is shown, for its pill and its line: `wait` — its rounds are used up, and the owner is asked —, `work` — it goes round —, `done` — it is over; '' — it has not gone back yet. */
export const ringTone = (f: OpenFlow, a: Arrow): '' | 'work' | 'wait' | 'done' => { const c = f.ring(a); return !c || (c.round < 2 && !c.waits) ? '' : c.waits ? 'wait' : c.over || !f.run?.open ? 'done' : 'work'; };
/** "back to 'Run the tests'" */
export const backTo = (g: Graph | null, a: Arrow): string => { const s = g && stepOf(g, a.to); return t('fl.ring.back', { step: s ? stepName(s) : '' }); };
/** what is done behind the last round: "ask me" */
export const thenWord = (then: unknown): string => (['ask', 'stop', 'go'].includes(then as string) ? t(`fl.ring.${then}`) : t('fl.f.newer'));
/** who decides at a condition */
export const byWords = (s: Step): string => (s.by === 'words' ? t(s.has === false ? 'fl.f.byHasNot' : 'fl.f.byHas') : !s.by || s.by === 'agent' ? t('fl.f.byAgent') : t('fl.f.newer'));
/** The text of a step and one grey line under it, where it has no fields: "Codex · gpt-6.2-sol", where to, who decides. (What the agent may do is said in the foot.) */
export function gistOf(s: Step, ws: string): { text: string; line: string } {
  const list = Array.isArray(s.words) ? s.words.filter((w): w is string => typeof w === 'string') : [];
  switch (s.kind) {
    case 'start': return s.how === 'event' ? { text: join(eventWord(s.on) || t(s.on ? 'fl.f.newer' : 'fl.ev.none'), watchWords(s, ws)), line: '' } : { text: s.how === 'schedule' ? cronWords(text(s.cron)) : !s.how || s.how === 'manual' ? t('fl.f.howHand') : s.how === 'webhook' ? t('fl.f.howHook') : t('fl.f.newer'), line: '' };
    case 'agent': return { text: text(s.task), line: engineWords(s, ws) };
    case 'bot': return { text: text(s.task), line: botWords(s, ws).words };
    case 'condition': return { text: s.by === 'words' ? text(s.question) || list.map((w) => `«${w}»`).join(', ') : text(s.question), line: byWords(s) };
    case 'ask': return { text: text(s.question) || t('fl.w.ask'), line: '' };
    case 'send': return { text: text(s.text) || t('fl.z.sendAnswer'), line: toWords(s).words };
    default: return { text: '', line: '' };
  }
}
/** What a step may do at its engine: a word of the service's table; '' — it is not read, or the word is newer than this page. */
const RIGHTS = ['asks', 'auto_mode', 'sandbox', 'none', 'cannot'];
const rightOf = (engine: string, mode: unknown): string => { const w = flows.rights[engine]?.[mode === 'auto' ? 'auto' : 'ask']; return w && RIGHTS.includes(w) ? w : ''; };
/** …in words: "works on its own, Claude Code checks each action". `open` — nothing is checked: that is said in the colour of a warning. */
export function rightWords(engine: string, mode: unknown): { words: string; open: boolean } { const w = rightOf(engine, mode); return { words: w ? t(`fl.z.${w}`) : '', open: w === 'none' }; }
/** The foot of a card at rest: what will happen here. */
export function restWords(s: Step, f: OpenFlow): string {
  switch (s.kind) {
    case 'start': {
      if (!s.how || s.how === 'manual') return t('fl.z.manual'); if (s.how === 'event' || s.how === 'webhook') return f.row && !f.row.enabled ? t('fl.z.offEvent') : heardWords(f.row?.start.how === s.how ? f.row.start.heard : null, s.how).words; if (s.how !== 'schedule') return t('fl.f.newer');
      // (one that is switched off begins never: no times are said that will not come)
      const zone = foreignZone(), row = f.row; if (row && !row.enabled) return t('fl.z.off'); const list = nextStarts(text(s.cron), zone ? 2 : 3) ?? (row?.next_at ? [row.next_at] : []); if (!list.length) return '';
      const [first, ...rest] = list.map(day); return join(rest.length ? t('fl.z.next', { first, rest: rest.join(', ') }) : first, zone ? t('fl.f.zone', { zone }) : '');
    }
    case 'agent': return rightWords(text(s.engine), s.mode).words;
    case 'bot': return t(s.chat === 'main' ? 'fl.z.botMain' : 'fl.z.botOwn');
    case 'condition': {
      if (s.by === 'words') return t('fl.z.words'); if (s.by && s.by !== 'agent') return t('fl.f.newer');
      const g = f.drawn, a = g && into(g, s.id).map((x) => stepOf(g, x.from)).find((x) => x && speaks(x.kind)); return a ? t(a.kind === 'bot' ? 'fl.z.askBot' : 'fl.z.askAgent', { step: stepName(a) }) : '';
    }
    case 'ask': return t('fl.z.ask');
    case 'send': return t(!text(s.text) ? 'fl.z.sendAnswer' : s.with_answer === false ? 'fl.z.sendText' : 'fl.z.sendBoth');
    default: return '';
  }
}

// ---------- faults
/** The kind a problem is always found at: the list has no scheme to take the step's name from, and the word of its kind stands for it. */
const AT: Record<string, string> = { empty: 'start', schedule: 'start', never: 'start', task: 'agent', engine: 'agent', engine_missing: 'agent', cannot_ask: 'agent', account: 'agent', login: 'agent', price: 'agent', question: 'condition', words: 'condition', no_agent: 'condition', agent_taken: 'condition', nothing: 'send', channel: 'send', channel_gone: 'send', channel_off: 'send', no_device: 'send', bot: 'bot', bot_gone: 'bot', event: 'start', chat_gone: 'start' };
/** The words of a problem; `g` — the scheme, for the name of its step. One this page does not know: `fl.p.other`. */
export function problemWords(p: Problem, g: Graph | null, ws: string): string {
  const s = (g && p.step ? stepOf(g, p.step) : null) ?? (p.kind ? p : AT[p.code] ? { id: p.step, kind: AT[p.code] } : null);
  const engine = s && 'engine' in s ? text(s.engine) : ''; const say = t(has(CODES.problem, p.code) ? `fl.p.${p.code}` : 'fl.p.other', { step: s ? stepName(s) : '\u0001', workspace: ws, engine: engine ? engineTitle(engine) : t('fl.k.agent') });
  return say.replace(/\s*[«“"]\u0001[»”"]/g, '');
}
/** …and short, where the name of the step is read already: on its card, on the strip. The whole sentence is three to five lines there, and what is cut is what to do. */
export const faultWords = (p: Problem, ws: string): string => (['workspace_gone', 'unreadable'].includes(p.code) ? problemWords(p, null, ws) : t(has(CODES.problem, p.code) ? `fl.q.${p.code}` : 'fl.q.other'));
// (a refusal names the step by its id: its name is in the scheme that is open)
hearProblems((p, ws) => problemWords(p, flows.schemeWith(p.step), ws));
/** Why an arrow or a step cannot be: `from` — the step the arrow leaves, `to` — the one it leads to. '' — nothing is said, the gesture ends. */
export function noWords(why: Why, g: Graph, from: string, to: string): string {
  const name = (id: string) => { const s = stepOf(g, id); return s ? stepName(s) : ''; };
  return why === 'gone' || why === 'exit' ? '' : t(`fl.no.${why}`, { from: name(from), to: name(to) });
}

// ---------- a step on its card
/** An answer in the two lines of a card: one line without the marks of Markdown, which say nothing there. (Not `plainText` of voice.svelte.ts, which is for reading aloud: it takes the
 *  underscores out of names like `report_timezone` too.) The service has cut the text, so a mark may have lost its pair: that one stays. */
export const answerLine = (md: string): string => oneLine(md
  .replace(/^ *(?:```|~~~).*$/gm, '').replace(/^[ :|-]*-{3,}[ :|-]*$/gm, '').replace(/^ *\|(.*?)\|? *$/gm, (_m, r: string) => r.split('|').map((c) => c.trim()).filter(Boolean).join(' · '))
  .replace(/^ *(?:> ?)+/gm, '').replace(/^ *#{1,6} +(.*?)[ #]*$/gm, (_m, h: string) => (/[.!?…:,;]$/.test(h) || !h ? h : `${h}.`)).replace(/^\s*[-*+] +(?:\[[ xX]\] +)?/gm, '• ').replace(/!?\[([^\]]*)\]\([^)]*\)/g, '$1')
  .replace(/\*\*(?=\S)(.+?)(?<=\S)\*\*/g, '$1').replace(/(?<![\p{L}\p{N}*])\*(?=[^\s*])(.+?)(?<=[^\s*])\*(?![\p{L}\p{N}*])/gu, '$1').replace(/(?<![\p{L}\p{N}_])(__?)(?=[^\s_])(.+?)(?<=[^\s_])\1(?![\p{L}\p{N}_])/gu, '$2')
  .replace(/(`+)(.+?)\1/g, '$2'));
/** The dot of a state (`.dot` of the app); a state that stands has the icon `pause` in its place. */
export const dotOf = (tone: Tone): string => ({ work: 'working', wait: 'waiting', fail: 'failed', done: 'ok' } as Partial<Record<Tone, string>>)[tone] ?? '';
/** The circle goes round, and it was before this round that the run went along this line: it stays drawn as gone — into the circle, or in it until the run comes there again and goes this way or another. */
export const walked = (from: Look, to: Look, exit: Exit): boolean => (exit === '' || (from.was ?? from.exit) === exit) && (to.was !== undefined || (!!to.again && from.tone === 'done'));
export function lookOf(s: Step, rs: RunStep | null, run: Run | null, f: OpenFlow): Look {
  const said = f.said, fault = f.past ? '' : f.fault(s.id), aged = f.aged(s.id), old = !aged || !run?.open ? '' : t(aged === 'none' ? 'fl.z.oldNone' : aged === 'words' && speaks(s.kind) ? 'fl.z.oldWords' : 'fl.z.oldRest');
  /** "round 2", once its circle has gone round */
  const lap = roundWords(rs);
  const rest = fault || old || restWords(s, f), warns = !!fault || !!old || (s.kind === 'agent' && rightWords(text(s.engine), s.mode).open);
  const look = (tone: Tone, mark: Look['mark'], line: string, foot = '', foots: Look['foots'] = '', note = old): Look => ({ tone, mark, line: join(lap, line), foot: foot || rest, foots: foot ? foots : warns ? 'warn' : '', can: rs?.can ?? [], exit: rs?.exit ?? '', note });
  const l = state(); if (f.cameBack(s.id)) l.again = true;
  // what the service refused stands at the step it was about until the next press
  return said?.step === s.id ? { ...l, foot: said.words, foots: 'bad' } : l;
  function state(): Look {
    if (!run || (!rs && run.open)) return look('rest', '', ''); if (!rs) return look('far', '', run.state === 'skipped' ? '' : t('fl.l.far'));
    // (its circle goes round once more, and its turn has not come yet: what stands there is of the round before)
    if (rs.old && run.open) { const none = rs.state === 'skipped'; return { ...look('queue', '', none ? t('fl.l.skipped') : s.kind === 'condition' && rs.exit ? t(`fl.sp.${rs.exit}`) : '', isQuiet(s.kind, rs) ? t('fl.l.quiet') : answerLine(rs.preview), 'said', ''), exit: '', ...(none ? {} : { was: rs.exit }) }; }
    const own = f.runGraph && stepOf(f.runGraph, s.id), kind = s.kind, need = () => needWords({ ...rs, question: text((own ?? s).question), step: s, project: f.ws });
    switch (rs.state) {
      case 'queued': return look('queue', '', t('fl.l.queued'));
      // (with other words on the card than the agent works by, those are said before what the last try brought)
      case 'working': return look('work', 'spin', kind === 'send' ? t('fl.l.sending') : kind === 'condition' ? t('fl.l.asking') : worked(rs), old ? '' : answerLine(rs.preview), 'said');
      case 'waiting': return look('wait', 'wait', t(rs.why === 'money' ? 'fl.l.money' : rs.why === 'rounds' ? 'fl.l.rounds' : rs.why === 'question' ? 'fl.l.question' : undecided(rs, kind) ? 'fl.l.unclear' : 'fl.l.waits'), need(), 'warn');
      case 'paused': return look('pause', 'pause', standWords(rs), laterWords(rs, f.ws), 'warn');
      case 'done': {
        // (a price nobody knows is left out here: there is no room for the words, and the head and the panel say it; nor is there for the sum beside a round)
        const own = rs.why === 'owner', line = kind === 'ask' ? t('fl.l.allowed') : kind === 'send' ? t('fl.l.sent') : speaks(kind) ? join(worked(rs), rs.cost_usd > 0 && !lap ? cost(rs) : '') : '';
        const foot = isQuiet(s.kind, rs) ? t('fl.l.quiet') : rs.why === 'led' ? t('fl.l.led') : own && kind === 'condition' ? t('fl.l.chose') : own ? [t('fl.l.took'), answerLine(rs.preview)].filter(Boolean).join(': ') : answerLine(rs.preview); return look('done', 'check', line, foot, 'said', aged === 'words' || aged === 'rest' ? t('fl.l.byOld') : '');
      }
      // (what stands on its card now is what "Retry" takes)
      case 'failed': return look('fail', 'alert', rs.attempt > 1 ? t('fl.l.failedN', { n: rs.attempt }) : t('fl.l.failed'), need(), 'bad', takes());
      case 'stopped': return rs.can.includes('retry') ? look('stop', '', t('fl.l.stopped'), need(), 'warn', takes()) : look('stop', '', t('fl.l.stopped'));
      case 'skipped': return look('skip', '', t('fl.l.skipped'));
      default: return look('rest', '', run.open ? t('fl.l.going') : '', oneLine((rs as RunStep).error), 'bad');
    }
  }
  function takes(): string { return aged && aged !== 'none' && rs!.can.includes('retry') ? t(aged === 'words' && speaks(s.kind) ? 'fl.z.takesWords' : 'fl.z.takesRest') : ''; }
}
/** What a step did in the run that is shown, in one line where it is told of whole: "waits for you since 03:24 · try 2 · 10 min · ≈ $0,12"; of one whose turn has
 *  not come, what it begins after. `bare` — its clock is in sight already */
export function tellWords(f: OpenFlow, id: string, bare = false): string {
  const run = f.run, r = f.stepRun(id), l = f.look(id), g = f.runGraph ?? f.drawn, own = (g && stepOf(g, id)) || (f.drawn && stepOf(f.drawn, id)) || null, kind = own?.kind ?? '', agent = speaks(kind), round = roundWords(r);
  if (!r) {
    if (!run?.open) return l.line; const ways = g ? into(g, id) : [], names = [...new Set(ways.map((a) => a.from))].flatMap((x) => { const s = stepOf(g!, x); return s ? [stepName(s)] : []; }), after = afterWords(names, ways.length === 1 ? ways[0].exit : '');
    return join(t('fl.l.notYet'), after ? t('fl.l.begins', { after }) : '');
  }
  const time = at(r.since), secs = flows.worked(r), word = r.state === 'waiting' ? t('fl.l.waitsSince', { time }) : r.state === 'working' ? (agent ? join(t('fl.l.going'), bare ? '' : clock(secs)) : l.line) : r.state === 'failed' ? join(l.line, time) : r.state !== 'done' ? l.line
    : kind === 'start' ? (run ? join(howWords(run), at(run.started_at)) : '') : kind === 'condition' ? join(`${t('fl.o.answer')}: ${t(r.exit === 'yes' ? 'fl.sp.yes' : 'fl.sp.no')}`, r.why === 'owner' ? t('fl.l.chose') : r.why === 'led' ? t('fl.l.led') : '') : agent ? t(r.why === 'owner' ? 'fl.l.took' : isQuiet(kind, r) ? 'fl.l.quiet' : 'fl.l.done') : kind === 'ask' ? t('fl.l.allowedAt', { time }) : kind === 'send' ? t('fl.l.sentAt', { time }) : l.line;
  // (the line of a card has its round already: `l.line`)
  return join([l.line, join(l.line, time)].includes(word) ? '' : round, word, r.attempt > 1 && r.state !== 'failed' && own ? t('fl.o.try', { n: r.attempt }) : '', agent && r.state !== 'working' && secs >= 1 ? span(secs) : '', cost(r));
}
/** "next try 03:29", "workspace stopped": the line of a step that stands */
export const standWords = (rs: Pick<RunStep, 'why' | 'next_at'>): string => (rs.next_at ? t(rs.why.startsWith('bot_') ? 'fl.l.goesAt' : 'fl.l.retryAt', { time: at(rs.next_at) }) : ({ workspace_stopped: t('fl.l.wsStopped'), workspace_away: t('fl.l.wsAway'), spending: t('fl.l.day'), bot_busy: t('fl.l.botBusy'), bot_paused: t('fl.l.botPaused'), bot_money: t('fl.l.botMoney'), bot_limit: t('fl.l.botLimit'), bot_slot: t('fl.l.botBusy') } as Record<string, string>)[rs.why] ?? t('fl.l.stands'));
/** why a step stands, and when it goes on */
export const laterWords = (rs: Pick<RunStep, 'why' | 'error' | 'next_at'>, ws: string): string => (has(CODES.later, rs.why) ? withError(`fl.u.${rs.why}`, rs.error, { workspace: ws, time: rs.next_at ? at(rs.next_at) : '' }) : oneLine(rs.error));

// ---------- a run
const TONES: Record<string, Tone> = { working: 'work', waiting: 'wait', paused: 'pause', failed: 'fail', done: 'done', stopped: 'stop', skipped: 'skip', queued: 'queue' };
export const toneOf = (r: Pick<Run, 'state'>): Tone => TONES[r.state] ?? 'rest';
const skipWords = (r: Run, ws: string): string => (has(CODES.skipped, r.why) ? t(`fl.v.${r.why}`, { workspace: ws }) : has(CODES.problem, r.why) ? problemWords({ step: r.step?.id ?? '', name: r.step?.name ?? '', kind: r.step?.kind ?? '', code: r.why, holds: 'start' }, null, ws) : oneLine(r.error));
/** A row of the runs or of the list: "waits for you", and beside it "Ask me · 19 min · ≈ $0,43"; of a skipped one — why. */
export function runWords(r: Run, ws: string): { tone: Tone; word: string; more: string } {
  const word = ({ working: 'going', waiting: 'waits', paused: 'stands', failed: r.why === 'owner' ? 'stands' : 'failed', done: 'done', stopped: 'stopped', skipped: 'skipped', queued: 'queued' } as Record<string, string>)[r.state];
  return { tone: toneOf(r), word: word ? t(`fl.l.${word}`) : r.open ? t('fl.l.going') : '', more: r.state === 'skipped' ? skipWords(r, ws) : r.state === 'stopped' && r.why === 'rounds' ? t('fl.l.rounds') : join(r.step ? stepName(r.step) : '', worked(r), cost(r)) };
}
/** "after 'Run the tests'", "after 'All passed?', on the answer 'no'", several steps under one word (the quotes of the language stand in its sentence: each name
gets a pair) */
export function afterWords(names: readonly string[], exit: Exit = ''): string {
  if (!names.length) return ''; const [head, tail] = t('fl.add.after', { step: '\u0001' }).split('\u0001'), open = head.slice(-1), shut = tail.slice(0, 1);
  return [head.slice(0, -1) + names.map((n) => open + n + shut).join(', ') + tail.slice(1), exit ? t(exit === 'yes' ? 'fl.add.yes' : 'fl.add.no') : ''].filter(Boolean).join(', ');
}
/** Whose the ways are, at their words: a condition by the name the owner gave it, else by what it asks */
export function askOf(s: Step): string { const q = s.kind === 'condition' && !oneLine(s.name) ? oneLine(text(s.question)) : ''; return !q ? stepName(s) : q.length > 80 ? `${q.slice(0, 79).trimEnd()}…` : q; }
/** The word of a way: "yes", "no"; an ordinary step has no question, and goes them all: "way 1 of 2, both are taken", "way 2 of 2"; a message beside the chain —
"alongside" */
export const wayWords = (w: { exit: Exit; n: number; of: number }): string => (w.exit ? t(w.exit === 'yes' ? 'fl.sp.yes' : 'fl.sp.no') : !w.n ? t('fl.sp.side') : t(w.n > 1 ? 'fl.sp.wayOf' : w.of === 2 ? 'fl.sp.wayBoth' : 'fl.sp.wayAll', { n: w.n, of: w.of }));
/** …and what stands before the step they come together at: "after the fork" — one of the answers was gone by —, "when both are ready"; `all` — so many ways were
gone, 0 — of a condition */
export const thenWords = (all: number): string => t(!all ? 'fl.sp.then' : all === 2 ? 'fl.sp.both' : 'fl.sp.all');
/** A place for a new step in the words of its row: "after 'Run the tests'", "after 'All passed?', on the answer 'yes'", "after 'Build the report', way 1", "…,
 *  alongside"; where ways come together — "after the fork, before 'Commit'", "when both are ready, before '…'", and of a fork inside another one, whose ways come
 *  to the same step, by its name. `ways` — false: the ways of an ordinary step have no number there (the canvas) */
export function placeWords(g: Graph, at: AddAt, ways = true): string {
  const name = (id: string) => { const s = stepOf(g, id); return s ? stepName(s) : ''; }, l = 'arrows' in at ? at.arrows : [], say = (...w: string[]) => w.filter(Boolean).join(', ');
  if (l.length > 1) {
    const to = l[0].to, id = partedAt(g, l), s = id ? stepOf(g, id) : null, inner = into(g, to).length > l.length, before = t('fl.add.before', { step: name(to) }); if (!s) return say(afterWords([...new Set(l.map((a) => name(a.from)))]), before);
    const all = s.kind === 'condition' ? 0 : out(g, s.id).filter((a) => !hangs(g, a.to)).length; return !inner ? say(thenWords(all), before) : all ? say(afterWords([stepName(s)]), thenWords(all), before) : say(t('fl.add.fork', { step: stepName(s) }), before);
  }
  const a = l[0] ?? ('from' in at ? at : null), w = ways && l[0] ? wayOf(g, l[0]) : null; return a ? say(afterWords([name(a.from)], a.exit), !w ? '' : t(w.n ? 'fl.sp.way' : 'fl.sp.side', { n: w.n })) : '';
}
/** What a "+" says of its place: "Insert a step after 'Run the tests'", "Insert a step: when both are ready, before
'Commit'" */
export const plusWords = (g: Graph, at: AddAt): string => `${t('fl.c.insert')}${'arrows' in at && at.arrows.length > 1 ? ':' : ''} ${placeWords(g, at)}`;
/** The step a run stands at in a row of the runs; of one that fell in two words why: "Run the tests: the provider's
limit" */
export function stepWords(r: Run): string { const s = r.step ? stepName(r.step) : ''; return r.state !== 'failed' || !(r.why === 'owner' || has(CODES.failed, r.why)) ? s : [s, t(`fl.s.${r.why}`)].filter(Boolean).join(': '); }
/** who started it: "by hand", "by the schedule" */
export const howWords = (r: Pick<Run, 'how'> & { what?: Heard_ | null }): string => (r.how === 'manual' ? t('fl.rl.manual') : r.how === 'schedule' ? t('fl.rl.schedule') : r.how === 'webhook' ? t('fl.rl.webhook') : r.how === 'event' ? heardWhat(r.what) || t('fl.rl.event') : '');
/** "run 14 goes on · 6:07 · $0,31", "run 14 waits for you since 03:24" */
export function headWords(r: Run, ws: string): string {
  const n = r.n; switch (r.state) {
    case 'working': return join(t('fl.h.working', { n }), worked(r), cost(r));
    case 'queued': return t('fl.h.queued', { n });
    case 'waiting': return r.why === 'money' ? t('fl.h.money', { n }) : r.why === 'rounds' ? t('fl.h.rounds', { n }) : t('fl.h.waiting', { n, time: at(r.since) });
    case 'paused': return t('fl.h.paused', { n });
    case 'failed': return r.open ? (r.why === 'owner' ? t('fl.h.held', { n }) : join(t('fl.h.failed', { n }), at(r.since))) : join(t('fl.h.failed', { n }), at(r.since), worked(r), cost(r));
    case 'done': return join(t('fl.h.done', { n }), worked(r), cost(r));
    case 'stopped': return join(t('fl.h.stopped', { n }), at(r.since));
    case 'skipped': return t('fl.h.skipped', { n, why: skipWords(r, ws) }).replace(/[:\s]+$/, '');
    default: return join(t('fl.run', { n }), r.open ? t('fl.l.going') : '', oneLine(r.error));
  }
}
/** …in pieces of which each is read whole or not at all, the last ones go where there is no room: "run 14 goes on", " · 6:07", " · $0.31"; "run 14 waits for you",
" since 03:24" */
export function headBits(r: Run, ws: string): string[] {
  const all = headWords(r, ws); if (r.state !== 'waiting') return all.split(' · ').map((w, i) => (i ? ` · ${w}` : w));
  const i = all.lastIndexOf(at(r.since)), head = i < 0 ? all : all.slice(0, i).replace(/\s+\S+\s*$/, ''); return head && head !== all ? [head, all.slice(head.length)] : [all];
}
/** The pill in the head: the open run, on the cards or not, else the one that is shown, and the step it stands at — "run 14 goes on · 6:07 · $0.31 · Mend", "run 14
 * stands · Mend: a retry at 03:29". */
export function pillWords(f: OpenFlow): string {
  const r = f.openRun ?? f.run; if (!r) return ''; const s = r.step ? stepName(r.step) : ''; if (r.state === 'skipped') return headWords(r, f.ws);
  const at_ = r.state === 'paused' ? f.standing : null; return join(headWords(r, f.ws), s && at_ ? `${s}: ${standWords(at_)}` : s);
}
/** What wants the owner while another row of the list is open: the run with the step it stands at, as the pill says it; one that fell while another way of the run still works — by its own name. */
export function callWords(f: OpenFlow, id: string): string { const r = f.run, s = f.runGraph && stepOf(f.runGraph, id); return !r || r.step?.id === id ? pillWords(f) : join(s ? stepName(s) : '', f.look(id).line); }
/** …and at rest the newest run, which nobody saw go: what came of it and when — "run 14 is done · 03:06", "run 14 failed · 03:06 · Run the tests" */
export const lastWords = (r: Run, ws: string): string => (r.state === 'skipped' ? headWords(r, ws) : join(t(`fl.h.${r.state === 'done' || r.state === 'stopped' ? r.state : 'failed'}`, { n: r.n }), at(r.since), r.state === 'failed' && r.step ? stepName(r.step) : ''));
/** a workspace that does not run, and will not by itself. Any other word of the tree — `unknown` while Coder is silent — is no reason: the service asks the core */
export const wsDown = (ws: string): boolean => has(['stopped', 'stopping', 'deleting', 'deleted'], data.project(ws)?.status ?? '');
/** a workspace that is not in the tree: it was deleted. (The service says so too, but what it has said of a workflow is a minute old at most) */
export const wsGone = (ws: string): boolean => !!ws && !!data.ws && !data.project(ws);
/** When and how it starts: `held` — it is on, but it will not start (`g` — the scheme, for the name of the step that holds it). */
export function startWords(row: FlowRow, g: Graph | null = null): { words: string; held: boolean } {
  if (row.start.how === 'manual') return { words: t('fl.on.hand'), held: false }; if (!row.enabled) return { words: t(row.start.how === 'schedule' ? 'fl.on.off' : 'fl.on.offEvent'), held: false };
  const p = row.problems.find((x) => x.holds), why = p ? problemWords(p, g, row.workspace) : wsGone(row.workspace) ? t('fl.p.workspace_gone', { workspace: row.workspace }) : wsDown(row.workspace) ? t('fl.on.wsStopped', { workspace: row.workspace }) : ''; if (why) return { words: t('fl.on.held', { why }), held: true };
  if (row.start.how === 'event' || row.start.how === 'webhook') { const h = heardWords(row.start.heard, row.start.how); return { words: h.bad ? t('fl.on.held', { why: h.words }) : row.start.how === 'event' ? join(eventWord(row.start.on), h.words) : h.words || t('fl.f.howHook'), held: h.bad }; }
  return row.next_at ? { words: join(row.start.how === 'schedule' ? cronWords(row.start.cron) : '', day(row.next_at)), held: false } : { words: t('fl.on.none'), held: false };
}
/** "$5 a run, $10 a day"; none — "no" */
export const limitWords = (row: Pick<FlowRow, 'limit_run_usd' | 'limit_day_usd'>): string => { const run = usd(row.limit_run_usd), day = usd(row.limit_day_usd); return row.limit_run_usd && row.limit_day_usd ? t('fl.lim.said', { run, day }) : row.limit_run_usd ? t('fl.lim.saidRun', { run }) : row.limit_day_usd ? t('fl.lim.saidDay', { day }) : t('fl.lim.none'); };
/** The name of a card for a reader: its kind, name and state, and the steps behind it — the scheme read without its lines. */
export function cardWords(g: Graph, s: Step, look: Look): string {
  const next = g.arrows.filter((a) => a.from === s.id).map((a) => { const to = stepOf(g, a.to); return to && isBack(a) ? `${a.exit ? `${t(a.exit === 'yes' ? 'fl.sp.yes' : 'fl.sp.no')}: ` : ''}${backTo(g, a)}` : to ? `${a.exit ? `${t(a.exit === 'yes' ? 'fl.sp.yes' : 'fl.sp.no')}: ` : ''}${stepName(to)}` : ''; }).filter(Boolean);
  return t('fl.c.card', { kind: kindWord(s.kind), name: stepName(s), state: look.line || look.foot, next: next.join(', ') || t('fl.c.last') }).replace(/\.(\s*\.)+/g, '.');
}
