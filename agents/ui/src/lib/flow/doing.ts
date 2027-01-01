// What the agent of a step does at this moment, in one line: the call of a tool that has no result yet, else its last words. No record of a chat in the tree has
// such a line, so the end of the chat's journal is read — of the one step that is told of, while it works and the page is seen: a look every three seconds, each
// for what is new since the last one alone.
import { ADAPTERS } from '../adapters';
import { api, type SessionEvent } from '../api';
import { data } from '../state.svelte';
import { oneLine } from '../flowsLite';
import { wsDown, wsGone } from './say';

const TAIL = 40, EVERY = 3000, RARELY = 30_000;
type Block = { type?: string; id?: string; name?: string; input?: unknown; text?: string; tool_use_id?: string };
/** Reads events in their order and says what is done after them: a command as it is written, any other tool by its name and what it is about. (What the agent's own helpers do is not said for it.) */
export function reader(engine: string): (l: readonly SessionEvent[]) => string {
  const open = new Map<string, string>(); let words = ''; const a = ADAPTERS[engine];
  const say = (name: string, input: unknown) => { const what = a?.toolSummary(name, input) ?? ''; return oneLine(name === 'Bash' && what ? what : `${a?.toolLabel(name) ?? name} ${what}`, 200); };
  return (l) => {
    for (const e of l) {
      if (e.parent_tool_use_id) continue; const blocks: Block[] = Array.isArray(e.content) ? (e.content as Block[]) : [];
      if (e.kind === 'assistant') for (const b of blocks) { if (b?.type === 'text' && oneLine(b.text)) { words = oneLine(b.text, 200); open.clear(); } else if (b?.type === 'tool_use' && typeof b.id === 'string') open.set(b.id, say(String(b.name ?? ''), b.input)); }
      else if (e.kind === 'tool_result') { for (const b of blocks) if (b?.type === 'tool_result' && typeof b.tool_use_id === 'string') { const was = open.get(b.tool_use_id); if (was) { words = was; open.delete(b.tool_use_id); } } }
    }
    return [...open.values()].at(-1) ?? words;
  };
}
/** Watches the chat of a step; `put` gets the line when there is one. Returns the end of it. A look that failed is made good by the next one: later each time, for a workspace that is silent is not
 *  asked every three seconds, and one that is known not to run is not asked at all. */
export function watchDoing(ws: string, chat: string, engine: string, put: (line: string) => void): () => void {
  let on = true, from = -1, failed = 0, timer: ReturnType<typeof setTimeout> | undefined; const read = reader(engine);
  const look = async () => {
    try {
      if (document.visibilityState !== 'hidden' && !wsDown(ws) && !wsGone(ws)) {
        if (from < 0) { const s = data.infoOf({ project: ws, kind: 'session', id: chat }) as { last_seq?: number } | null; from = Math.max(0, (s?.last_seq || (await api.sessionGet(ws, chat)).info.last_seq || 0) - TAIL); }
        const l = await api.sessionEvents(ws, chat, from, undefined, true); if (!on) return; if (l.length) { from = Math.max(from, ...l.map((e) => e.seq)); const line = read(l); if (line) put(line); } failed = 0;
      }
    } catch { failed++; }
    if (on) timer = setTimeout(() => void look(), Math.min(EVERY * 2 ** failed, RARELY));
  };
  void look(); return () => { on = false; clearTimeout(timer); };
}
