// What a request of an agent waiting for the owner's decision is about (`PendingReq` of "Inbox"): a question, or a tool and its
// command or path. One place for "Inbox" (sections/Inbox.svelte) and for the second line of a worker in the list of bots, "waits
// for you: Edit · path".
import type { PendingReq } from './api';

/** the agent asks a question (Claude Code's AskUserQuestion, a question of Codex) */
export const isQuestion = (p: PendingReq) => p.tool_name === 'AskUserQuestion' || p.kind === 'codex_question';
/** The plan an agent asks to approve (Claude Code's `ExitPlanMode` carries its whole text), '' — none: over "Allow" it is read whole
 *  (PlanText.svelte), not as the beginning of its JSON */
export const planOf = (p: { tool_name?: string; input?: any }): string => (p.tool_name === 'ExitPlanMode' && typeof p.input?.plan === 'string' && p.input.plan.trim() ? p.input.plan : '');
/** what a tool is asked to do: Bash — the command; Write, Edit, Read, MultiEdit — the path; anything else — its input, cut at 200 */
export function pendingSummary(p: PendingReq): string {
  const i = p.input ?? {};
  if (p.tool_name === 'Bash') return i.command ?? '';
  if (['Write', 'Edit', 'Read', 'MultiEdit'].includes(p.tool_name)) return i.file_path ?? i.path ?? '';
  // (an engine over ACP whose adapter is an older one: its choices are no word of what is asked)
  if (p.kind === 'acp' && Object.keys(i).every(k => k === 'options')) return '';
  const s = JSON.stringify(i); return s.length > 200 ? s.slice(0, 200) + '…' : s;
}
/** The change of files a request asks for, line by line, of an engine that says it with its request alone: Codex and an engine over ACP (`diff` of its input),
 *  DeepSeek Harness by the input of the call. '' — none. (A change of Claude Code is in its call, over the request in the feed.) */
export function changeOf(p: { tool_name?: string; kind?: string; provider?: string; input?: any }): string {
  const i = p.input ?? {};
  if (![p.kind, p.provider].some(k => k === 'acp' || k === 'codex' || k === 'codex_file') || !['Edit', 'Write', 'MultiEdit'].includes(p.tool_name ?? '')) return '';
  if (typeof i.diff === 'string' && i.diff.trim()) return i.diff.trim();
  const said = (t: unknown, sign: string) => (typeof t === 'string' && t ? t.replace(/\n$/, '').split('\n').map(l => `${sign} ${l}`) : []);
  const lines = [...said(i.old_string, '-'), ...said(i.new_string ?? i.content, '+')];
  return lines.length ? [`--- ${i.file_path ?? i.path ?? ''}`, ...lines].join('\n') : '';
}
/** Not all that is asked for stands in the record (`cut`), or none of it (an older adapter): the chat may have more */
export const partly = (p: PendingReq): boolean => p.cut === true || (p.kind === 'acp' && !isQuestion(p) && Object.keys(p.input ?? {}).every(k => k === 'options')) || (p.kind === 'codex_file' && !changeOf(p));
/** what of a tool's input says what the tool is asked to do, the first found in this order */
const SAYS = ['url', 'pattern', 'path', 'file_path', 'query', 'description'] as const;
/** A request in one line of the list of bots: the text of a question; "Bash · command", "Edit · path"; any other tool — its name and the first of
 *  `SAYS` its input has in words ("WebFetch · https://…"), else its name alone: never its input as JSON in a line — "Inbox" show that in a block
 *  of code (`pendingSummary`) */
export function pendingLine(p: PendingReq): string {
  if (isQuestion(p)) { const q = (p.input?.questions as { question?: unknown }[] | undefined)?.[0]?.question; return typeof q === 'string' ? q : ''; }
  const i = (p.input ?? {}) as Record<string, unknown>;
  const what = p.tool_name === 'Bash' || ['Write', 'Edit', 'Read', 'MultiEdit'].includes(p.tool_name) ? pendingSummary(p) : SAYS.map(k => i[k]).find((v): v is string => typeof v === 'string' && v.trim() !== '') ?? '';
  return [p.tool_name, what].filter(Boolean).join(' · ');
}
