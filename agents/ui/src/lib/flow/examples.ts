// The four examples a new workflow begins with. The names are in the owner's language, the tasks in English: the owner decided so for the bots' templates. What is
// asked at a condition is in his language too: when the agent answers neither yes nor no, the question is put to him. An example names no model, no account and no
// channel, its agents have the rights a new step has (graph.ts `modeOf`), and one with a schedule begins switched off. No runes: node builds them as they are. The
// words come through `ctx.t`.
import { modeOf, type Graph, type Rights, type Step } from './graph';

/** `timed` — it has a schedule: "the schedule is off at first" */
export const EXAMPLES = [{ id: 'review', timed: false }, { id: 'night', timed: true }, { id: 'report', timed: true }, { id: 'empty', timed: false }] as const;
export type ExampleId = (typeof EXAMPLES)[number]['id'];
/** `engines` — installed in the workspace, Claude Code and Codex first (`flows.engines`); `rights` — of the service; `language` — of the interface, by its English name, '' for English: the owner
 *  approves the answers and reads them on the phone, and a step answers in the language of its task; `n` — the number of a workflow without a name of its own */
export interface ExampleCtx { engines: readonly string[]; rights: Rights; t: (key: string, params?: Record<string, unknown>) => string; language: string; n?: number }
/** …of the interface's four */
export const LANGUAGE: Record<string, string> = { en: '', ru: 'Russian', uk: 'Ukrainian', es: 'Spanish' };

const TASKS = {
  check: 'Review the uncommitted changes in the working tree. What the agent that made them says about them is below; check whether it is true. Change nothing. List only real defects: the file, the line, what goes wrong and when. If there are none, say so.',
  fix: 'Repair the defects listed below. Where you do not agree with one, leave it and say why. Run the tests that cover the change. Say what you repaired.',
  tests: 'Run the whole test suite. Change nothing. Say how many tests passed and how many failed, and name every failed test with its reason in one line.',
  mend: 'Repair what failed. Do not commit. Say what you changed and why.',
  commit: 'Commit the changes in the working tree with a short message that says what was repaired. Do not push.',
  report: 'Write a short report on this project for the last seven days from its git history: what was done, what is unfinished, what needs attention. Twenty lines at most. Change nothing.',
} as const;
const newId = (): string => { const b = new Uint8Array(8); crypto.getRandomValues(b); return `s${[...b].map((x) => 'abcdefghijklmnopqrstuvwxyz0123456789'[x % 36]).join('')}`; };

export function build(id: ExampleId, { engines, rights, t, language, n = 1 }: ExampleCtx): { name: string; graph: Graph } {
  const asks = engines.filter((e) => rights[e]?.ask !== 'cannot'), can = asks.length ? asks : engines;
  // the one that does the work, and another one to look at it
  const E1 = can.includes('claude') ? 'claude' : can[0] ?? '', E2 = can.includes('codex') && E1 !== 'codex' ? 'codex' : can.find((e) => e !== E1) ?? E1;
  const step = (kind: string, name: string, more: Record<string, unknown>): Step => ({ id: newId(), kind, name: name ? t(`fl.x.${name}`) : '', ...more });
  const start = (cron = '') => step('start', '', { how: cron ? 'schedule' : 'manual', cron, event: '', contains: '' });
  const agent = (name: string, engine: string, task: string) => step('agent', name, { engine, model: '', effort: '', account: '', mode: modeOf(engine, rights), task: task && language ? `${task} Write your answer in ${language}.` : task });
  const ask = (words: string) => step('ask', '', { question: t(`fl.x.${words}`) }), send = (text = '') => step('send', '', { to: 'phone', channel: '', text, with_answer: !text });
  /** one behind another */
  const chain = (...steps: Step[]): Graph => ({ v: 1, placed: false, steps, arrows: steps.slice(1).map((s, i) => ({ from: steps[i].id, to: s.id, exit: '' as const })) });
  switch (id) {
    // (its first task is the owner's to write: the card says so, and the run cannot begin without it)
    case 'review': return { name: t('fl.x.review'), graph: chain(start(), agent('do', E1, ''), agent('check', E2, TASKS.check), agent('fix', E1, TASKS.fix), send()) };
    case 'report': return { name: t('fl.x.report'), graph: chain(start('0 9 * * 1'), agent('write', E1, TASKS.report), ask('sendAsk'), send()) };
    case 'night': {
      const passed = step('condition', 'passed', { by: 'agent', question: t('fl.x.passedAsk'), words: [], has: true }), good = send(t('fl.x.passedText')), mend = agent('mend', E2, TASKS.mend);
      const g = chain(start('0 3 * * *'), agent('tests', E1, TASKS.tests), passed), rest = chain(mend, ask('commitAsk'), agent('commit', E1, TASKS.commit));
      return { name: t('fl.x.night'), graph: { ...g, steps: [...g.steps, good, ...rest.steps], arrows: [...g.arrows, { from: passed.id, to: good.id, exit: 'yes' }, { from: passed.id, to: mend.id, exit: 'no' }, ...rest.arrows] } };
    }
    default: return { name: t('fl.n.name', { n }), graph: chain(start(), agent('', E1, '')) };
  }
}
