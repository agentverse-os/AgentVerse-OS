// The turn an answer stands in, by the events of the feed: which files its calls wrote, whether the answer is the last word of it. Nothing of the page is read here: node reads it in the checks.
import { tidy, type Trail } from './answerFiles';

export interface Turn {
  /** the answer is the last word of its turn, and the turn is over */ last: boolean;
  /** the files its calls made or wrote whole; those they only corrected */ made: string[]; fixed: string[];
  /** when it began and ended, ms by the workspace's clock; 0 — not known. A turn that goes on has no end */ from: number; till: number;
  /** it has done something — a call, or it answers a worker's word —: a file older than it may not be the one it means */ worked: boolean;
  /** what the agent said after this answer in the same turn: a file stands as a tile once, under the last words that name it */ later: string[];
  /** where the agent worked until then, `own` — in this turn alone: read when it is not clear which file a name means */ trail: (own?: boolean) => Trail;
  /** what the workers of a bot said until then, the latest first, and the folder each of them works in */ workers: () => Word[];
}
export interface Word { dir: string; text: string }
/** an answer with no turn around it (what a worker said, the last word of a subagent) is a last word */
export const NO_TURN: Turn = { last: true, made: [], fixed: [], from: 0, till: 0, worked: false, later: [], trail: () => ({ files: [], folders: [], told: '', said: '' }), workers: () => [] };
interface Ev { seq: number; ts: number; kind: string; [k: string]: any }

const WRITES = /^(?:Write|Edit|MultiEdit|NotebookEdit)$/;
const plain = (c: any): string => (typeof c === 'string' ? c : Array.isArray(c) ? c.map((b) => plain(b?.text ?? b?.content ?? '')).join('\n') : '');
/** The files the calls of these events wrote: by the inputs each engine gives them (Claude Code and DeepSeek Harness — `Write` and `Edit`; Codex — one call for a patch, `changes`; pi and the others by ACP — `Edit` with the whole text in
 *  it, or with what is replaced) and by what the calls came back with. A relative path is told from `dir` */
export function wroteIn(events: readonly Ev[], dir: string): { made: string[]; fixed: string[] } {
  const said = new Map<string, { text: string; error: boolean }>(), made = new Set<string>(), fixed = new Set<string>();
  for (const e of events) if (e.kind === 'tool_result') for (const b of e.content ?? []) if (b?.type === 'tool_result') said.set(b.tool_use_id, { text: plain(b.content), error: !!b.is_error });
  for (const e of events) if (e.kind === 'assistant') for (const b of e.content ?? []) {
    if (b?.type !== 'tool_use' || !WRITES.test(b.name)) continue; const i = b.input ?? {}, back = said.get(b.id); if (back?.error) continue;
    const patch = Array.isArray(i.changes), paths: unknown[] = patch ? i.changes.map((c: any) => c?.path ?? c) : [i.file_path ?? i.path ?? i.filePath ?? i.notebook_path];
    // (a patch of Codex shows a new file whole, a corrected one by pieces; "has been updated" — Claude Code, of a file that was there)
    const whole = patch ? !!back && !/^@@ /m.test(back.text) : b.name === 'Write' ? !/ has been (?:updated|overwritten)/.test(back?.text ?? '') : b.name === 'Edit' && typeof i.content === 'string' && !['old_string', 'oldText', 'old_str', 'edits'].some((k) => k in i);
    for (const p of paths) { const x = typeof p !== 'string' || !p ? null : /^~?\//.test(p) ? tidy(p) : dir ? tidy(`${dir}/${p}`) : null; if (x) (whole ? made : fixed).add(x); }
  }
  // (made, and then corrected: it is what the turn has made)
  return { made: [...made], fixed: [...fixed].filter((p) => !made.has(p)) };
}

/** The folder of a worker, by his id; '' — it is not known */
type FolderOf = (worker: string) => string;
/** What is kept of a long talk: its last signs, `room` of them */
const kept = (room: number) => { const l: string[] = []; return { add(s: string) { if (room > 0 && s) { l.push(s.slice(0, room)); room -= s.length; } }, get all() { return l.join('\n'); } }; };
/** Where the agent worked until the event `z`, by its calls: the files they name, the commands with what they wrote back (the last 200 000 signs of it), the folders they ran in — Codex tells it of each command, the others went there by `cd` —, and for a chat that stands in home the folder of home its files lie in;
 *  by what was said: the paths in the words of the agent, of the owner and of a bot's workers, the folders of those. `a` — not before that event */
export function trailOf(events: readonly Ev[], z: number, dir: string, folderOf: FolderOf = () => '', a = 0): Trail {
  const files = new Set<string>(), folders = new Set<string>(), told = kept(200_000), said = kept(100_000), whole = (p: unknown) => (typeof p !== 'string' || !p ? null : /^~?\//.test(p) ? tidy(p) : dir ? tidy(`${dir}/${p}`) : null), home = /^(?:\/home\/[^/]+|\/root)$/.test(dir);
  for (let i = z; i >= a && i > z - 800 && files.size < 60 && folders.size < 4; i--) {
    const e = events[i]; if (e.kind === 'tool_result') for (const b of e.content ?? []) told.add(plain(b?.content));
    if (e.kind === 'user') { said.add(plain(e.content)); const d = e.bot_event?.worker ? folderOf(e.bot_event.worker) : ''; if (d) folders.add(d); } if (e.kind !== 'assistant') continue;
    for (const b of [...(e.content ?? [])].reverse()) {
      if (b?.type === 'text') said.add(plain(b.text)); if (b?.type !== 'tool_use') continue; const n = b.input ?? {}; if (typeof n.command === 'string') told.add(n.command);
      for (const p of [n.file_path, n.path, n.filePath, n.notebook_path, ...(Array.isArray(n.changes) ? n.changes.map((c: any) => c?.path ?? c) : []), ...(Array.isArray(n.locations) ? n.locations.map((l: any) => l?.path) : [])]) {
        const f = whole(p); if (!f) continue; files.add(f); const first = home && f.startsWith(`${dir}/`) ? f.slice(dir.length + 1).split('/') : []; if (first.length > 1 && !first[0].startsWith('.')) folders.add(`${dir}/${first[0]}`);
      }
      const went = typeof n.command === 'string' ? [...n.command.matchAll(/(?:^|&&|;|\n|\()\s*cd\s+(?:"([^"]+)"|'([^']+)'|([^\s;&|)]+))/g)].map((m) => m[1] ?? m[2] ?? m[3]) : [];
      let at = whole(n.cwd) ?? dir; const was = n.cwd ? [at] : []; for (const p of went) { at = (/^~?\//.test(p) ? tidy(p) : at ? tidy(`${at}/${p}`) : null) ?? at; was.push(at); } for (const d of was.reverse()) if (d) folders.add(d);
    }
  }
  return { files: [...files], folders: [...folders], told: told.all, said: said.all };
}
/** …the workers whose words stand before `z`: eight of them at most */
function workersOf(events: readonly Ev[], z: number, folderOf: FolderOf): Word[] {
  const out: Word[] = []; for (let i = z; i >= 0 && i > z - 800 && out.length < 8; i--) { const id = events[i].kind === 'user' && events[i].bot_event?.worker, dir = id ? folderOf(id) : ''; if (dir) out.push({ dir, text: plain(events[i].content) }); } return out;
}

const ms = (ts: unknown): number => (typeof ts === 'number' && ts > 0 ? (ts < 1e11 ? ts * 1000 : ts) : 0);
/** The turn of the text `content[block]` of the event `seq`; `over` — nothing goes on in the chat now. `drawn` — whether the feed shows a text (the quiet mark of a bot is not shown). Null — there is no such event */
export function turnAt(events: readonly Ev[], seq: number, block: number, dir: string, over: boolean, drawn: (seq: number, block: number) => boolean = () => true, folderOf: FolderOf = () => ''): Turn | null {
  let lo = 0, hi = events.length - 1; while (lo < hi) { const m = (lo + hi) >> 1; if (events[m].seq < seq) lo = m + 1; else hi = m; } if (events[lo]?.seq !== seq) return null;
  // (a message begins a turn — the owner's, an event of a bot's workers —; its result, a stop or the end of the process ends it)
  const opens = (e: Ev) => e.kind === 'user' && !e.parent_tool_use_id, ends = (e: Ev) => e.kind === 'result' || e.kind === 'interrupt' || (e.kind === 'exit' && e.quiet !== true);
  let a = lo, z = lo; while (a > 0 && !opens(events[a]) && !ends(events[a - 1])) a--; while (z + 1 < events.length && !ends(events[z]) && !opens(events[z + 1])) z++;
  const later: string[] = [];
  for (let i = lo; i <= z; i++) { const e = events[i]; if (e.kind === 'assistant' && !e.parent_tool_use_id && !e.local) (e.content ?? []).forEach((b: any, k: number) => { if ((i > lo || k > block) && b?.type === 'text' && b.text?.trim() && drawn(e.seq, k)) later.push(b.text); }); }
  const closed = ends(events[z]) || z + 1 < events.length || over, all = events.slice(a, z + 1), worked = all.some((e) => !!e.bot_event?.worker || (e.kind === 'assistant' && (e.content ?? []).some((b: any) => b?.type === 'tool_use')));
  return { last: closed && !later.length, ...wroteIn(all, dir), from: ms(events[a].ts), till: closed ? ms(events[z].ts) : Infinity, worked, later, trail: (own) => trailOf(events, z, dir, folderOf, own ? a : 0), workers: () => workersOf(events, z, folderOf) };
}
