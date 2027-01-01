// A worker's own copy of the repository. A worker works in a copy when its conversation's directory is one: `<main
// copy>/.worktrees/<name>` — its record has nothing else of it. What the copy holds comes two ways. The Git panel's own route
// (`GET …/git/worktrees?cwd=<main copy>`) says it now: its branch, whether it holds changes not committed (`changes`), whether it
// is there at all — read while the facts are shown and the workspace runs. What only git's counting says — how many commits it
// has that the main copy's HEAD lacks (`ahead`), whether the main copy has moved on since (`main_ahead`), whether its work is in
// the main copy already (`in_main`), whether the bot may remove it (`removable`) — the app knows only as the bot was told it: the
// answers of `read_worker` (`copy`), `list_workers` (`copies`) and `start_worker` (`copy`) in the bot's feed, as of the moment of
// the answer, and says so. A copy the bot removed — the answer of `remove_copy` (`removed`, or `gone` already) and the line
// `copy_removed` of its diary — is gone, when that is later than the Git panel's list and than the other answers about it.
// Merging a copy is the owner's, in the Git panel; the bot never merges. Everything here is the workspace's word: a name and a
// branch are one line, a number a safe count, a time one that can be true.
import type { SessionEvent } from './api';
import type { DiaryLine } from './botContext';
import { bounded } from './bounds';
import { botTool, toolJson } from './bots';
import { oneLine } from './botWorkers';

/** Where a copy is: its main copy (the repository's main worktree), its name (the directory under `.worktrees`), its path */
export interface CopyAt { main: string; name: string; path: string }
/** The copy a conversation works in, by its directory (agentd botcopies.rs: a worker in a copy has the copy's directory, or one
 *  under it); null — not a copy */
/** The longest path the app reads of the workspace */
const PATH_MAX = 4096;
export function copyAt(cwd: string | null | undefined): CopyAt | null {
  const m = typeof cwd === 'string' && cwd.length <= PATH_MAX ? /^(\/.*?[^/])\/\.worktrees\/([^/]+)(?:\/.*)?$/.exec(cwd) : null;
  if (!m || m[2] === '.' || m[2] === '..') return null;
  return { main: m[1], name: m[2], path: `${m[1]}/.worktrees/${m[2]}` };
}
/** What the bot was told of a copy, and when (seconds): its branch, the commits of its HEAD the main copy's HEAD lacks, its
 *  changes not committed, the main copy's commits it lacks, whether its work is in the main copy already, whether the bot may
 *  remove it; `gone` — it was removed (`gone` of a copy `read_worker` found removed; `removed` of the answer of `remove_copy`).
 *  A number that is not a safe count is not known (null) */
export interface CopySaid { name: string; branch: string | null; ahead: number | null; uncommitted: number | null; mainAhead: number | null; inMain: boolean; removable: boolean | null; gone: boolean; at: number;
  /** (the adapter's look) git did not answer for the copy (`error` in place of its numbers): nothing is known of it */
  unread?: boolean }
/** A copy's name as the adapter makes it (`bot-<slug>-<title>-<suffix>`), or as the owner's worktree may be named */
const NAME = /^[\w.-]{1,200}$/;
export function copySaid(v: unknown, at: number): CopySaid | null {
  if (!v || typeof v !== 'object' || Array.isArray(v)) return null;
  const r = v as Record<string, any>;
  if (typeof r.copy !== 'string' || !NAME.test(r.copy)) return null;
  return { name: r.copy, branch: oneLine(r.branch, 100) || null, ahead: bounded(r.ahead, 'count'), uncommitted: bounded(r.uncommitted, 'count'), mainAhead: bounded(r.main_ahead, 'count'),
    inMain: r.in_main === true, removable: typeof r.removable === 'boolean' ? r.removable : null, gone: r.gone === true || r.removed === true, at };
}
/** The adapter's own look at a bot's copies (`GET /agents/api/bots/{id}/copies`): what `list_workers` says of each copy, the same
 *  whatever the bot asked, whatever its engine, on any device. `at` — when git was asked (seconds; the adapter keeps an answer ten
 *  seconds while nothing changes; an answer that does not say — when it came); `max` — how many copies the bot may have; `error` — the
 *  bot's record of its copies does not read (there are none then), the adapter's words in one line */
export interface CopiesLook { at: number; copies: CopySaid[]; max: number | null; error: string | null }
/** At most so many copies a bot (agentd `COPIES_MAX`) */
const COPIES_MAX = 10;
/** The answer of the route, within bounds: each copy once by its name, ten at most, as of the answer's time (none said — `now`,
 *  seconds); a copy whose numbers git did not give (`error`) is `unread`. Null — not an answer of a known shape */
export function copiesLook(v: unknown, now: number): CopiesLook | null {
  if (!v || typeof v !== 'object' || Array.isArray(v)) return null;
  const o = v as Record<string, unknown>; const at = bounded(o.at, 'time');
  const copies: CopySaid[] = []; const seen = new Set<string>();
  for (const c of Array.isArray(o.copies) ? o.copies.slice(0, COPIES_MAX * 4) : []) {
    const s = copySaid(c, at ?? now);
    if (!s || seen.has(s.name)) continue;
    seen.add(s.name); copies.push(typeof (c as Record<string, unknown>).error === 'string' && !s.gone ? { ...s, unread: true } : s);
    if (copies.length === COPIES_MAX) break;
  }
  const max = bounded(o.copies_max, 'count');
  return { at: at ?? now, copies, max: max != null && max >= 1 && max <= COPIES_MAX ? max : null, error: oneLine(o.error, 300) || null };
}
/** What the app holds of a bot's copies by the route: the last look that came (`look`; null — none yet) and what came of the last read —
 *  `ok`; `stopped` — the workspace is stopped (409): the last look stays, said with its time; `none` — no answer (any failure but 409): no
 *  data, not an error of the workspace. A 502 (a core from before, or an adapter that does not answer) is said the way of before instead —
 *  state.svelte.ts `copiesUnrouted` */
export interface CopiesKept { look: CopiesLook | null; state: 'ok' | 'stopped' | 'none' }
/** What is said of copy `name` where the route is read, and by what: `look` — the adapter's look of now; `kept` — its last look, of before
 *  (the workspace is stopped — `up` is false, or the service said so —, or the last read failed): said with its time; `told` — what the
 *  bot was told, as before the route: the copy is not in the look (the bot removed it, and was told so later than the look; git did not
 *  answer for it; nothing was read) and the bot's feed or its diary has a word of it. `none` — nothing is known of it at all where
 *  something should be: the workspace is stopped, the read failed, the record of the copies does not read, git did not answer for it — "no
 *  data". A look that came and reads (no `error`) names every copy of the bot — ten at most —: one it does not name is gone (`gone`, by
 *  the look), whatever the bot was told before it; only a word to the bot later than the look (a copy made since) is said, until the next
 *  look */
export interface CopyKnown { said: CopySaid | null; by: 'look' | 'kept' | 'told' | null; none: boolean }
export function copyKnown(kept: CopiesKept | null | undefined, told: CopySaid | null | undefined, name: string, up: boolean): CopyKnown {
  // (null — a workspace that runs, not read yet: nothing is said, nothing is missing)
  const state = !up ? 'stopped' : kept?.state ?? null;
  const look = kept?.look ?? null;
  const c = look?.copies.find(x => x.name === name) ?? null;
  if (c && !c.unread && !(told?.gone && told.at > c.at)) return { said: c, by: state === 'ok' ? 'look' : 'kept', none: false };
  if (!c && look && !look.error && !(told && told.at > look.at)) return { said: { name, branch: told?.branch ?? null, ahead: null, uncommitted: null, mainAhead: null, inMain: false, removable: null, gone: true, at: look.at }, by: state === 'ok' ? 'look' : 'kept', none: false };
  if (told) return { said: told, by: 'told', none: false };
  return { said: null, by: null, none: state != null && (state !== 'ok' || !!c?.unread || !!kept?.look?.error) };
}
/** The copies the bot removed, as its diary has them (`copy_removed`: `copy`, `branch`; the time of the line) */
export function copiesRemoved(lines: readonly DiaryLine[]): CopySaid[] {
  const out: CopySaid[] = [];
  for (const l of lines) { const s = l.kind === 'copy_removed' ? copySaid({ copy: l.data.copy, branch: l.data.branch, removed: true }, l.ts) : null; if (s) out.push(s); }
  return out;
}
/** The text of a tool's result: a string, or the text blocks of a list */
const resultText = (c: unknown): string => (typeof c === 'string' ? c : Array.isArray(c) ? c.map(b => (b && typeof b === 'object' && typeof b.text === 'string' ? b.text : '')).join('') : '');
/** The tools whose answers tell the bot of its copies */
const TELLING = new Set(['start_worker', 'read_worker', 'list_workers', 'remove_copy']);
/** A bot on an engine other than Claude Code calls its tools as a command of its shell, `cloudos-agentd bot <tool> …` (agentd
 *  bots.rs `commands_section`; the path of the program before it, the engine's shell around it), and the command prints the tool's
 *  answer as JSON (`cli_run`); its engine gives the call as `Bash` with its `command` (Codex codex.rs `tool_call`, acp.rs,
 *  agy.rs). The tool the command calls; null — not one */
const COMMAND_TOOL = /(?:^|[\s'"/;&|(`])cloudos-agentd['"]?\s+bot\s+([a-z_]{1,40})(?=$|[\s'";&|)`])/;
export function commandTool(input: unknown): string | null {
  const c = input && typeof input === 'object' ? (input as Record<string, unknown>).command : null;
  const m = typeof c === 'string' && c.length <= 100_000 ? COMMAND_TOOL.exec(c) : null;
  return m ? m[1] : null;
}
/** What a bot's feed says of its copies: the latest answer about each one (by its name) of `start_worker`, `read_worker`,
 *  `list_workers` and `remove_copy` (the answer is the copy itself) — its MCP tools, or the same tools as a command of its shell
 *  whose whole output is the answer's JSON (a bot on Codex, pi, Oh My Pi, Antigravity). A result that failed, was cut short in the
 *  feed (lite) or is not JSON tells nothing */
export function copiesTold(events: readonly SessionEvent[]): CopySaid[] {
  const calls = new Map<string, string>(); const out = new Map<string, CopySaid>();
  for (const e of events) {
    const blocks: any[] = Array.isArray(e.content) ? e.content : [];
    if (e.kind === 'assistant') {
      for (const b of blocks) {
        const n = b?.type !== 'tool_use' ? null : botTool(b.name) ?? (b.name === 'Bash' ? commandTool(b.input) : null);
        if (n && TELLING.has(n) && typeof b.id === 'string') calls.set(b.id, n);
      }
      continue;
    }
    if (e.kind !== 'tool_result') continue;
    for (const b of blocks) {
      const n = b?.type === 'tool_result' && !b.is_error && !b.truncated ? calls.get(b.tool_use_id) : undefined;
      const o = n ? toolJson(resultText(b.content)) : null;
      if (!o) continue;
      const at = bounded(e.ts, 'time') ?? 0;
      for (const c of n === 'list_workers' ? (Array.isArray(o.copies) ? o.copies : []) : n === 'remove_copy' ? [o] : [o.copy]) { const s = copySaid(c, at); if (s && at >= (out.get(s.name)?.at ?? 0)) out.set(s.name, s); }
    }
  }
  return [...out.values()];
}
/** A worktree of the Git panel's list as the copies read it: its path, its branch, its changes not committed */
export interface Listed { path: string; branch: string | null; changes: number }
/** The Git panel's list of a repository's worktrees and when it was read (ms, this device's clock) */
export interface Worktrees { at: number; list: Listed[] }
/** One item of the list (agentd fs.rs `parse_worktrees`) as the workspace gave it, within bounds: an object with an absolute path
 *  within the limit of a path; its branch one line of at most 100 (as a copy says it), its changes a safe count — else it is
 *  left out */
export function listed(v: unknown): Listed | null {
  if (!v || typeof v !== 'object' || Array.isArray(v)) return null;
  const r = v as Record<string, unknown>;
  if (typeof r.path !== 'string' || !r.path.startsWith('/') || r.path.length > PATH_MAX) return null;
  return { path: r.path, branch: oneLine(r.branch, 100) || null, changes: bounded(r.changes, 'count') ?? 0 };
}
/** A copy as the owner is told of it: its name, its branch (the Git panel's, else the bot's answer's, else its name), whether it
 *  holds changes not committed now (null — the Git panel's route was not read), whether it is gone — by the bot's answer that it
 *  was removed when that is later than the Git panel's list (or there is no list), else by the list —, and what the bot was told
 *  of it last (null — nothing yet) */
export interface CopyView { name: string; branch: string; dirty: boolean | null; gone: boolean; said: CopySaid | null }
export function copyView(at: CopyAt, live: Worktrees | null | undefined, said: CopySaid | null | undefined): CopyView {
  // (the list of a repository has its main worktree first: an empty one is not read)
  const read = !!live?.list.length; const w = read ? live!.list.find(x => x.path.replace(/\/+$/, '') === at.path) : undefined;
  const removed = !!said?.gone && (!read || said.at * 1000 > live!.at);
  const branch = (!removed && w?.branch) || said?.branch || oneLine(at.name, 100);
  return { name: at.name, branch, dirty: w && !removed ? w.changes > 0 : null, gone: removed || (read && !w), said: said ?? null };
}
