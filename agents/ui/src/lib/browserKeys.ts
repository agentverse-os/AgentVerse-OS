// What is typed over the agent's browser (AgentBrowser.svelte), as the page behind the picture is told it: the keys of a keyboard, and the text of a phone's —
// which gives no keys, but a field that changes: letters, a word put in the place of another, a word whole from its suggestions.

/** The codes a page knows the keys by: without its code Enter, an arrow or Ctrl+A does nothing there */
const CODES: Record<string, number> = { Enter: 13, Backspace: 8, Tab: 9, Escape: 27, ArrowLeft: 37, ArrowUp: 38, ArrowRight: 39, ArrowDown: 40, Delete: 46, Home: 36, End: 35, PageUp: 33, PageDown: 34, Insert: 45, ' ': 32 };
/** Letters and digits by the key itself, not by what it types: Ctrl+A is Ctrl+A on a Russian layout too */
const codeOf = (key: string, code: string): number | undefined => CODES[key] ?? (/^Key[A-Z]$/.test(code) ? code.charCodeAt(3) : /^Digit\d$/.test(code) ? code.charCodeAt(5) : undefined);
/** A key as the message of it: what it types goes with the press — Enter types too: a line, a form sent */
export function keyMessage(type: 'keyDown' | 'keyUp', k: { key: string; code: string; modifiers: number }): Record<string, unknown> {
  const m: Record<string, unknown> = { kind: 'key', type, key: k.key, code: k.code, modifiers: k.modifiers }, code = codeOf(k.key, k.code);
  if (code != null) m.windowsVirtualKeyCode = code;
  // (with Ctrl a key types nothing — but with Alt besides, which is AltGr of a layout that has its "@" there)
  const text = k.key === 'Enter' ? '\r' : k.key.length === 1 && (!(k.modifiers & 2) || k.modifiers & 1) ? k.key : '';
  if (type === 'keyDown' && text) m.text = text;
  return m;
}
/** The keys a phone's field does not take for itself */
export const isMove = (key: string): boolean => /^(?:Arrow(?:Left|Right|Up|Down)|Tab|Escape|Home|End|PageUp|PageDown|Delete)$/.test(key);

/** Something always stands in the field before what is typed, or Backspace over what the page had before would change nothing and tell nothing. A line end: no part of a word to the
 *  phone's suggestions */
export const PAD = '\n';
const parts = (() => { const s = typeof Intl !== 'undefined' && 'Segmenter' in Intl ? new Intl.Segmenter() : null; return (t: string): string[] => (s ? [...s.segment(t)].map(x => x.segment) : [...t]); })();
/** What the page has to do to have in the end what the field has: so many characters back, then this text; a line end in it is Enter */
export function typedSince(was: string, now: string): { back: number; text: string } {
  const a = parts(was), b = parts(now); let same = 0;
  while (same < a.length && same < b.length && a[same] === b[same]) same++;
  return { back: a.length - same, text: b.slice(same).join('') };
}
