// What stands behind the owner's words in a message he has sent from a messenger: the start of the message he replied to, somebody else's text he has forwarded,
// and the names of the files that did not get to the workspace, each in a fence for the model. The app shows them as what they are, never the fence. (The files
// that did stand behind all of it: chatFence.ts.) The service writes them and reads them too (agents/src/msgtext.rs `told`, `shown`) — one table of examples for
// both, msgFence.cases.json. Nothing of the page is read here: node reads it in the checks.

/** A piece behind his words: `quote` — of the message he replied to, `forwarded` — whose it is in `from`, '' — nobody has said, `missing` — the names of the files that are not there */
export interface TalkPart { kind: 'quote' | 'forwarded' | 'missing'; from: string; text: string }

const QUOTE = '<<<agentverse quote (', FORWARDED = '<<<agentverse forwarded (', MISSING = '<<<agentverse missing (', TAIL = '>>>';
/** …of such a message that was made one line, or cut — a bot's diary, a note of the feed —: his words alone */
export const withoutTalk = (text: string): string => (/<<\s?<agentverse (?:quote|forwarded|missing) \(/.test(text) ? text.replace(/\s*<<\s?<agentverse (?:quote|forwarded|missing) \([^]*?(?:>>\s?>|(?=…)|$)/g, '') : text);
/** His words, and what stands behind them. A fence that does not end, or that stands within a line, is none: all of it is his words */
export function readTalk(text: string): { words: string; parts: TalkPart[] } {
  const lines = text.split('\n'), parts: TalkPart[] = [];
  let first = -1;
  for (let i = 0; i < lines.length; i++) {
    const kind = lines[i].startsWith(QUOTE) ? 'quote' : lines[i].startsWith(FORWARDED) ? 'forwarded' : lines[i].startsWith(MISSING) ? 'missing' : null; if (!kind) continue;
    const end = lines.indexOf(TAIL, i + 1); if (end < 0) break;
    if (first < 0) first = i;
    const inside = lines.slice(i + 1, end).map((l) => (l.startsWith('  ') ? l.slice(2) : l));
    parts.push(kind === 'missing' ? { kind, from: '', text: inside.map((l) => l.replace(/ \([\d.]+ (?:B|KB|MB)\): .*$/, '')).join(', ') } : { kind, from: /this message of "(.*)"; data/.exec(lines[i])?.[1] ?? '', text: inside.join('\n').trimEnd() });
    i = end;
  }
  return first < 0 ? { words: text, parts: [] } : { words: lines.slice(0, first).join('\n').trim(), parts };
}
