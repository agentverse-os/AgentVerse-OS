// The fields of a step as data: a card of the canvas and the page of a step draw the same list. What a row opens — the menu of its choices, the model picker — is
// here too, so both choose in one way: a choice is one act of the scheme (`f.set`). A word this page does not know is said as such: its row opens nothing, and
// nothing is put in its place.
import { ADAPTERS } from '../adapters';
import type { Bot, Caps } from '../api';
import { SIZE, stepName } from '../flowsLite';
import { t } from '../i18n';
import { menu, type MenuItem, type MenuOpts } from '../menu.svelte';
import { DSH_KEY_MODELS, listedRows } from '../modelPick';
import { modelPicker, type ModelPickerSource } from '../modelPicker.svelte';
import { kindIcon, kindName, notify } from '../notify.svelte';
import { accountsFor, autoAccount, data, engineIcon, engineTitle, modelsFor, ui } from '../state.svelte';
import { toasts } from '../toast.svelte';
import { untrack } from 'svelte';
import { backs, exitsOf, goesBack, into, isBack, keyOf, stepOf, type Exit, type Step } from './graph';
import { flows, knows, type OpenFlow } from './open.svelte';
import { botWords, byWords, engineWords, eventWord, EVENTS, gistOf, iconOf, modeWord, problemWords, restWords, rightWords, speaks, toWords } from './say';
import { pauseOf } from '../botPause';

/** One choice of a row; `off` — it cannot be taken, and `hint` says why; `warn` — what it means is a warning. */
export interface Choice { id: string; label: string; hint: string; icon?: string; face?: string; on: boolean; off: boolean; warn?: boolean; pick: () => void }
/** `words` — what is chosen now; `bad` — it needs the owner; `still` — it opens nothing (a word newer than this page). For the page, which has more room than a card: `choices`, and
 *  `hint` — what the present choice means (`risk` — that is a warning). */
export type Row = { t: 'row'; key: string; icon: string; /** the avatar of the bot that is chosen: the page shows him in place of the icon */ face?: string; label: string; words: string; bad?: boolean; open: (el: HTMLElement) => void; still?: boolean; choices?: Choice[]; hint?: string; risk?: boolean };
export interface TextPart { t: 'text'; key: 'task' | 'question' | 'words' | 'text'; label: string; value: string; ph: string; max: number; min: 1 | 2 }
/** What opens in a box of its own under its row, on the page unfolded: the schedule (`time`), what a start by an event looks at (`watch`), its web address (`hook`). (What they say in words — "every day at 03:00" — is `gistOf` of the step) */
export interface WhenPart { t: 'when'; label: string; of: 'time' | 'watch' | 'hook' }
export type Part = Row | TextPart | WhenPart;

const text = (v: unknown): string => (typeof v === 'string' ? v : '');
/** the schedule a start gets when it had none: every day at nine */
const FIRST = '0 9 * * *';

// ---------- menus
/** A menu at the button that opens it; the same button closes it again. */
export function menuAt(el: HTMLElement, items: MenuItem[], opts: MenuOpts = {}) { if (menu.open && menu.anchor === el) menu.close(); else menu.show(el, items, opts); }
const asItems = (l: Choice[]): MenuItem[] => l.map((c) => ({ label: c.label, hint: c.hint || undefined, warn: c.warn, icon: c.icon, face: c.face, checked: c.on, disabled: c.off, on: c.pick }));
const row = (key: string, icon: string, label: string, words: string, choices: Choice[], more: Partial<Row> = {}): Row => ({ t: 'row', key, icon, label, words, choices, open: (el) => menuAt(el, asItems(choices)), ...more });
/** a word of `how`, `mode`, `by` or `to` that came after this page */
const newer = (key: string, icon: string, label: string): Row => ({ t: 'row', key, icon, label, words: t('fl.f.newer'), bad: true, still: true, open: () => {} });

// ---------- the fields
/** The way the engine is signed in: "Sign-in: Personal ChatGPT"; '' — none is chosen, or it is gone (its fault says
so). */
const wayWords = (s: Step): string => { const a = text(s.account); if (!a) return ''; const label = a === 'gate' ? t('set.gate') : data.accounts.find((x) => x.id === a)?.label; return label ? t('fl.f.way', { label }) : ''; };

/** Whom a condition could ask: the one step before it is an "Agent" nobody earlier in the scheme asks already. Else the words why not. */
function whyNoAgent(f: OpenFlow, s: Step): string {
  const g = f.graph; if (!g) return ''; const l = into(g, s.id), a = l.length === 1 ? stepOf(g, l[0].from) : null; const say = (code: string) => problemWords({ step: s.id, name: stepName(s), kind: s.kind, code, holds: 'start' }, g, f.ws);
  // (where a circle comes back to it nobody alone stands before it)
  if (!a || !speaks(a.kind) || backs(g).some((x) => x.to === s.id)) return say('no_agent'); const me = g.steps.findIndex((x) => x.id === s.id);
  return g.steps.some((x, i) => i < me && x.kind === 'condition' && x.by !== 'words' && into(g, x.id).some((y) => y.from === a.id)) ? say('agent_taken') : '';
}

/** The channels are read once somebody shows a sending; a read that failed is tried again a little later. (Not here and now: this runs while the page is being drawn.) */
let asked = 0;
function wantChannels() { if (notify.loaded || notify.loading || Date.now() - asked < 15_000) return; asked = Date.now(); queueMicrotask(() => void notify.load()); }

/** The fields of a step, top to bottom; none — a kind newer than this page. */
export function partsOf(f: OpenFlow, s: Step): Part[] {
  const set = (v: Record<string, unknown>) => () => f.set(s.id, v);
  switch (s.kind) {
    case 'start': {
      const how = s.how ?? 'manual', timed = how === 'schedule', heard = how === 'event', hook = how === 'webhook', label = t('fl.f.how'); if (!['manual', 'schedule', 'event', 'webhook'].includes(how as string)) return [newer('how', 'clock', label)];
      const choices: Choice[] = [
        { id: 'manual', label: t('fl.f.howHand'), hint: '', icon: 'play', on: how === 'manual', off: false, pick: set({ how: 'manual' }) },
        // (the schedule that was there before comes back)
        { id: 'schedule', label: t('fl.f.howTime'), hint: '', icon: 'clock', on: timed, off: false, pick: set({ how: 'schedule', cron: text(s.cron).trim() || FIRST }) },
        // (what it waited for before comes back, too; the first time a commit)
        ...(knows('starts') || heard || hook ? [{ id: 'event', label: t('fl.f.howEvent'), hint: t('fl.f.howEventHint'), icon: 'zap', on: heard, off: false, pick: set({ how: 'event', on: text(s.on) || 'commit', gap: s.gap ?? 10 }) },
          { id: 'webhook', label: t('fl.f.howHook'), hint: t('fl.f.howHookHint'), icon: 'link', on: hook, off: false, pick: set({ how: 'webhook' }) }] : []),
      ];
      const at = row('how', iconOf(s), label, t(timed ? 'fl.f.howTime' : heard ? 'fl.f.howEvent' : hook ? 'fl.f.howHook' : 'fl.f.howHand'), choices, how === 'manual' ? { hint: restWords(s, f) } : {});
      if (timed) return [at, { t: 'when', label: t('fl.f.often'), of: 'time' }]; if (hook) return [at, { t: 'when', label: t('fl.hk.title'), of: 'hook' }]; if (!heard) return [at];
      const on = text(s.on), known = !on || !!eventWord(on), events = EVENTS.map((e): Choice => ({ id: e, label: eventWord(e), hint: '', on: on === e, off: false, pick: set({ on: e }) }));
      return [at, known ? row('on', 'zap', t('fl.f.on'), eventWord(on) || t('fl.ev.none'), events, { bad: !on }) : newer('on', 'zap', t('fl.f.on')), ...(on && known ? [{ t: 'when', label: t('fl.ev.what'), of: 'watch' } as WhenPart] : [])];
    }
    case 'agent': {
      const engine = text(s.engine), rights = flows.rights, known = !Object.keys(rights).length || !!rights[engine];
      const task: TextPart = { t: 'text', key: 'task', label: t('fl.f.task'), value: text(s.task), ph: t('fl.f.taskPh'), max: SIZE.task, min: 2 };
      const model: Row = { t: 'row', key: 'engine', icon: engine ? engineIcon(engine) : 'cpu', label: t('fl.f.engine'), words: engineWords(s, f.ws), bad: !engine || !known, hint: wayWords(s), open: (el) => openPicker(f, s, el) };
      const mode = s.mode ?? 'ask'; if (mode !== 'ask' && mode !== 'auto') return [task, model, newer('mode', 'shield', t('fl.f.mode'))];
      const choices = (['ask', 'auto'] as const).map((m): Choice => { const r = rightWords(engine, m); return { id: m, label: modeWord(m), hint: r.words, warn: r.open, on: mode === m, off: rights[engine]?.[m] === 'cannot', pick: set({ mode: m }) }; }), now = rightWords(engine, mode);
      return [task, model, row('mode', 'shield', t('fl.f.mode'), modeWord(mode), choices, { bad: rights[engine]?.[mode] === 'cannot', hint: now.words, risk: now.open })];
    }
    case 'bot': {
      const w = botWords(s, f.ws), here = flows.bots(f.ws), main = s.chat === 'main', known = !s.chat || main || s.chat === 'own';
      const who = here.map((b): Choice => ({ id: b.id, label: b.name, hint: botNow(b, f.ws), face: b.avatar, on: s.bot === b.id, off: false, pick: set({ bot: b.id }) }));
      const task: TextPart = { t: 'text', key: 'task', label: t('fl.f.task'), value: text(s.task), ph: t('fl.f.taskBot'), max: SIZE.task, min: 2 };
      const where = known ? row('chat', 'chat', t('fl.f.where'), t(main ? 'fl.f.chatMain' : 'fl.f.chatOwn'), [{ id: 'own', label: t('fl.f.chatOwn'), hint: t('fl.f.chatOwnHint'), on: !main, off: false, pick: set({ chat: 'own' }) }, { id: 'main', label: t('fl.f.chatMain'), hint: t('fl.f.chatMainHint'), on: main, off: false, pick: set({ chat: 'main' }) }], { hint: t(main ? 'fl.f.chatMainHint' : 'fl.f.chatOwnHint') }) : newer('chat', 'chat', t('fl.f.where'));
      return [task, row('bot', 'bot', t('fl.f.bot'), w.name, who, { bad: w.bad, still: !who.length, face: here.find((b) => b.id === s.bot)?.avatar, hint: w.bad ? '' : t('fl.z.bot') }), where];
    }
    case 'condition': {
      const by = s.by ?? 'agent', label = t('fl.f.by'), has = s.has !== false;
      const question: TextPart = { t: 'text', key: 'question', label: t('fl.f.question'), value: text(s.question), ph: t('fl.f.questionPh'), max: SIZE.question, min: 1 }; if (by !== 'agent' && by !== 'words') return [question, newer('by', 'bot', label)];
      const words: TextPart = { t: 'text', key: 'words', label: t('fl.f.words'), value: wordsOf(s.words).join('\n'), ph: t('fl.f.wordsPh'), max: SIZE.words * (SIZE.word + 1), min: 1 };
      const no = whyNoAgent(f, s), choices: Choice[] = [
        { id: 'agent', label: t('fl.f.byAgent'), hint: no, on: by === 'agent', off: !!no, pick: set({ by: 'agent' }) },
        { id: 'has', label: t('fl.f.byHas'), hint: '', on: by === 'words' && has, off: false, pick: set({ by: 'words', has: true }) },
        { id: 'hasNot', label: t('fl.f.byHasNot'), hint: '', on: by === 'words' && !has, off: false, pick: set({ by: 'words', has: false }) },
      ];
      return [by === 'words' ? words : question, row('by', 'bot', label, byWords(s), choices, { hint: restWords(s, f) })];
    }
    case 'ask': return [{ t: 'text', key: 'question', label: t('fl.f.question'), value: text(s.question), ph: t('fl.w.ask'), max: SIZE.question, min: 2 }];
    case 'send': {
      const to = s.to ?? 'phone', own = text(s.text), both = s.with_answer !== false, body: TextPart = { t: 'text', key: 'text', label: t('fl.f.text'), value: own, ph: t('fl.f.textPh'), max: SIZE.text, min: 2 }, now = toWords(s);
      const what = own ? [row('with', 'chat', t('fl.f.with'), t(both ? 'fl.f.withYes' : 'fl.f.withNo'), [true, false].map((v): Choice => ({ id: v ? 'both' : 'text', label: t(v ? 'fl.f.withYes' : 'fl.f.withNo'), hint: '', on: both === v, off: false, pick: set({ with_answer: v }) })))] : [];
      wantChannels(); if (to !== 'phone' && to !== 'channel') return [newer('to', 'send', t('fl.f.to')), body, ...what];
      const choices: Choice[] = [{ id: 'phone', label: t('fl.f.toPhone'), hint: '', icon: 'bell', on: to === 'phone', off: false, pick: set({ to: 'phone' }) },
        ...notify.channels.map((c): Choice => ({ id: c.id, label: c.enabled === false ? t('fl.f.toOff', { name: c.name }) : c.name, hint: kindName(c.kind), icon: kindIcon(c.kind), on: to === 'channel' && s.channel === c.id, off: false, pick: set({ to: 'channel', channel: c.id }) }))];
      return [row('to', 'send', t('fl.f.to'), now.words, choices, { bad: now.bad, hint: !notify.loaded && notify.error ? t('fl.o.failed', { why: notify.error }) : '' }), body, ...what];
    }
    default: return [];
  }
}
/** What a bot does now, beside his name: free, with the owner, paused. (A step that waits its turn says so itself) */
function botNow(b: Bot, ws: string): string {
  if (pauseOf(b)) return t('fl.f.botPaused'); const s = b.chat_session ? (data.infoOf({ project: ws, kind: 'session', id: b.chat_session }) as { status?: string } | null) : null; return t(s && ['working', 'waiting', 'starting'].includes(s.status ?? '') ? 'fl.f.botBusy' : 'fl.f.botFree');
}
/** the phrases of an exact check as they are kept */
export const wordsOf = (v: unknown): string[] => (Array.isArray(v) ? v.filter((w): w is string => typeof w === 'string') : []);
/** …and out of what was typed, one per line: trimmed, none empty, none twice. `over` — some did not fit (20 of 200 characters) and are not in the list. */
export function readWords(typed: string): { list: string[]; over: boolean } {
  const all = [...new Set(typed.split('\n').map((l) => l.trim()).filter(Boolean))], fit = all.filter((l) => [...l].length <= SIZE.word);
  return { list: fit.slice(0, SIZE.words), over: fit.length < all.length || fit.length > SIZE.words };
}

/** Which field a problem of the service is about: on the page it stands under that field, else over all of them. */
const AT: Record<string, string> = { task: 'task', engine: 'engine', engine_missing: 'engine', account: 'engine', login: 'engine', price: 'engine', cannot_ask: 'mode', question: 'question', words: 'words', no_agent: 'by', agent_taken: 'by', channel: 'to', channel_gone: 'to', channel_off: 'to', no_device: 'to', schedule: 'when', never: 'when', bot: 'bot', bot_gone: 'bot', unchecked: 'mode', event: 'on', chat_gone: 'when' };
/** The problems of a step in words, by field; '' — of the step itself. */
export function faultsOf(f: OpenFlow, s: Step, parts: Part[]): Map<string, string> {
  const out = new Map<string, string>(), here = new Set(parts.map((p) => (p.t === 'when' ? 'when' : p.key)));
  for (const p of f.problems) if (p.step === s.id) { const k = AT[p.code] && here.has(AT[p.code]) ? AT[p.code] : ''; if (!out.has(k)) out.set(k, problemWords(p, f.graph, f.ws)); }
  return out;
}

// ---------- the model picker for a step
/** The way a step with no way of its own goes: the project's account if it is this engine's, else the core's choice, else for Codex its first subscription that stands; null — the gate. */
export function routeOf(s: Step, ws: string): string | null {
  const engine = text(s.engine), account = text(s.account); if (account) return account === 'gate' ? null : account;
  const own = accountsFor(engine), given = data.projectAccounts[ws]; if (given && own.some((a) => a.id === given)) return given;
  return autoAccount(engine, ws)?.id ?? (engine === 'codex' ? own.find((a) => a.kind === 'subscription' && !data.accountsBlocked[a.id] && !a.needs_login)?.id : undefined) ?? null;
}
/** What a chat of the engine would say of its models: there is none to ask, so the general lists. (Without `efforts` the engine's own levels stand; an empty list would take the slider away.) */
function capsOf(engine: string, ws: string, route: string | null): Caps {
  // (DeepSeek Harness names other models on a key of its own than through the gate)
  const rows = listedRows(engine === 'dsh' && route !== null ? DSH_KEY_MODELS : modelsFor(engine, ws), data.gateCatalog[ws] ?? [], { default: '' }).filter((r) => r.value !== null);
  return { provider: engine, commands: [], models: rows.map((r) => ({ value: r.value, label: r.label, context: r.context })) } as unknown as Caps;
}
const owners = new Map<string, object>();
/** The picker of the chats, for a step: nothing is running, no history, no speed; what it hands over goes into the step in one act. */
export function openPicker(f: OpenFlow, s: Step, el: HTMLElement) {
  const id = s.id, ws = f.ws, key = `${f.id}|${id}`; if (f.locked) return;
  if (!text(s.engine)) f.set(id, { engine: flows.engines(ws)[0] ?? 'claude' });
  void data.loadEngines(ws); void data.loadGateCatalog(ws); el.dataset.modelPicker = '';   // (a press on the button that opened it is the picker's to judge)
  const step = (): Step => (f.graph && stepOf(f.graph, id)) || s, engine = () => (ADAPTERS[text(step().engine)] ? text(step().engine) : flows.engines(ws).find((e) => ADAPTERS[e]) ?? 'claude');
  const source: ModelPickerSource = {
    of: 'step', near: true, started: false, working: false, fixedEngine: false, canSwitch: true, canNew: false, next: null, left: null, tier: null, warn: () => '',
    get project() { return ws; }, get adapter() { return ADAPTERS[engine()]; }, get caps() { return capsOf(engine(), ws, routeOf(step(), ws)); },
    get model() { return text(step().model) || null; }, get effort() { return text(step().effort) || null; }, get account() { return routeOf(step(), ws); },
    refused: (e) => { const r = flows.rights; return Object.keys(r).length && !r[e] ? t('fl.f.engineNo', { engine: engineTitle(e) }) : ''; },
    get anchor() { return el.isConnected ? el : null; },
    apply: async (c) => {
      const now = step(), v: Record<string, unknown> = text(now.engine) === engine() ? {} : { engine: engine() };
      if (c.engine) Object.assign(v, { engine: c.engine.engine, account: c.engine.account || 'gate', model: c.engine.model ?? '', effort: c.engine.effort ?? '' });
      else {
        // (a model was chosen under the heading of a way the step does not name: that way goes with it, or the step would run on another one)
        if (c.account !== undefined) v.account = c.account || 'gate'; else if (c.model && !text(now.account)) v.account = routeOf(now, ws) ?? 'gate';
        if (c.model) v.model = c.model.value ?? ''; if (c.effort !== undefined) v.effort = c.effort ?? '';
      }
      f.set(id, v);
    },
    startOn: async () => {}, toAccounts: () => { ui.settingsTab = 'accounts'; ui.section = 'settings'; ui.popen = false; },
  };
  let owner = owners.get(key); if (!owner) owners.set(key, (owner = {})); modelPicker.toggle(owner, source, { focus: 'search', opener: el });
}

// ---------- what a step's menu and the actions of its page share
/** "Connect with…": the other steps by their names. One that may not be connected is dim, with the reason; one that is connected has a tick, and a press takes that
 *  arrow away. `order` — of the steps, the scheme's by itself; `done` — an arrow to that step was drawn or taken away. */
export function connectItems(f: OpenFlow, from: string, exit: Exit, order?: readonly string[], done?: (to: string, on: boolean) => void): MenuItem[] {
  const g = f.graph; if (!g) return []; const named = new Map<string, number>(); for (const s of g.steps) named.set(stepName(s), (named.get(stepName(s)) ?? 0) + 1);
  const steps = order ? order.map((x) => stepOf(g, x)).filter((s): s is Step => !!s) : g.steps;
  return steps.filter((s) => s.id !== from && s.kind !== 'start').map((s): MenuItem => {
    const name = stepName(s), arrow = g.arrows.find((a) => keyOf(a) === `${from}|${exit}|${s.id}`), why = arrow ? null : f.refusal(from, exit, s.id), again = arrow ? isBack(arrow) : !why && goesBack(g, from, s.id);
    // (two steps of one name are told apart by what they do)
    const like = (named.get(name) ?? 0) > 1 ? gistOf(s, f.ws).text.slice(0, 80) : '';
    return { icon: iconOf(s), label: name, checked: !!arrow, disabled: !!why, hint: (arrow ? t(again ? 'fl.ring.cut' : 'fl.c.cut') : why ? f.whyWords(why, from, s.id) : again ? t('fl.ring.again') : like) || undefined, on: () => { if (arrow) f.cut(arrow); else if (f.connect(from, exit, s.id)) return; done?.(s.id, !arrow); } };
  });
}
/** …as a menu; over eight steps it has a field to search by. */
export function connectAt(el: HTMLElement, f: OpenFlow, from: string, exit: Exit) { const l = connectItems(f, from, exit); menuAt(el, l, l.length > 8 ? { search: true, placeholder: t('fl.m.connect') } : {}); }
/** "Put it after…", of a step nothing leads to: the steps it may stand behind, a condition by each of its answers. (Its own "Connect with…" draws the arrow the
 *  other way: a step that is told to be connected could not be, but from the settings of another one.) `done` — it stands behind that step now. */
export function afterItems(f: OpenFlow, to: string, done?: (from: string) => void): MenuItem[] {
  const g = f.graph; return !g ? [] : g.steps.filter((s) => s.id !== to).flatMap((s) => exitsOf(s.kind).map((exit): MenuItem => {
    // (a step that stands behind it: the arrow would lead back, and nothing would lead to it still)
    const why = goesBack(g, s.id, to) ? 'circle' as const : f.refusal(s.id, exit, to); return { icon: iconOf(s), label: [stepName(s), exit ? t(exit === 'yes' ? 'fl.add.yes' : 'fl.add.no') : ''].filter(Boolean).join(' · '), hint: why ? f.whyWords(why, s.id, to) : undefined, disabled: !!why, on: () => { if (!f.connect(s.id, exit, to)) done?.(s.id); } };
  }));
}
export function afterAt(el: HTMLElement, f: OpenFlow, to: string) { const l = afterItems(f, to); menuAt(el, l, l.length > 8 ? { search: true, placeholder: t('fl.m.after') } : {}); }

/** "Go back to the step…": the steps that stand before this one, the nearest first; one a circle cannot begin at is dim, with the reason. */
export function returnItems(f: OpenFlow, from: string, exit: Exit): MenuItem[] {
  const g = f.graph; if (!g) return []; const near = [from]; for (let i = 0; i < near.length; i++) for (const a of into(g, near[i])) if (!near.includes(a.from)) near.push(a.from);
  return near.slice(1).flatMap((id): MenuItem[] => { const s = stepOf(g, id); if (!s || s.kind === 'start') return []; const why = f.refusal(from, exit, id); return [{ icon: iconOf(s), label: stepName(s), hint: (why ? f.whyWords(why, from, id) : gistOf(s, f.ws).text.slice(0, 80)) || undefined, disabled: !!why, on: () => { f.connect(from, exit, id); } }]; });
}
export function returnAt(el: HTMLElement, f: OpenFlow, from: string, exit: Exit) { const l = returnItems(f, from, exit); menuAt(el, l, l.length > 8 ? { search: true, placeholder: t('fl.m.back') } : {}); }

let told: { id: number; stop: () => void } | null = null;
const forget = () => { const was = told; told = null; if (was) { toasts.drop(was.id); was.stop(); } };
/** What went away out of sight, with "Undo": one such line at a time, and only while nothing was changed after it — the button would take back another act then. */
export function tellUndo(f: OpenFlow, words: string) {
  untrack(() => {
    forget(); const after = f.graph, id = toasts.push(words, 'info', { label: t('fl.undo'), run: () => { f.undo(); } }), late = setTimeout(forget, 9000);
    const drop = $effect.root(() => { $effect(() => { if (f.graph !== after) untrack(forget); }); }); told = { id, stop: () => { clearTimeout(late); drop(); } };
  });
}
