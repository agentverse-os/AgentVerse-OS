// The names of files marked in an answer as it is drawn (the rule is answerFiles.ts). Md.svelte calls it on what the sanitizer has let through, before that
// becomes the page: the sanitizer takes `data-` attributes off the agent's own markup, so a mark on the page is always ours. A mark is nothing to the eye until
// the workspace has said that the file is there (answerLook.svelte.ts). data-wf — the path as the answer names it; data-how — by a link, in backticks, in plain
// words, as a picture; data-place — a place in the file was meant; data-dir — a folder by the way it is written; data-more — the longer readings of a name in
// plain words (JSON)
import { codeName, linkName, shownName, textNames, type How, type Name, type Named } from './answerFiles';

/** the addresses a link of an answer may lead to; anything else is a file of the workspace or no link at all */
const ADDRESS = /^\s*(?:https?:|mailto:|\/\/)/i;
/** the sanitizer's own rule of addresses, and beside it `file:` and `app.ts:12`: they are gone from the page when `markNames` is done, and what they named is marked */
export const LINKS_TO_MARK = /^(?:(?:(?:f|ht)tps?|mailto|tel|callto|sms|cid|xmpp|matrix|file|sandbox|computer):|[^a-z]|[a-z+.-]+(?:[^a-z+.\-:]|$)|[\w+-]+(?:\.[\w+-]+)+:\d)/i;

/** `links` — the links and the pictures alone: an answer that is being written is drawn anew with every word, and its names are looked at when it is finished */
export function markNames(frag: DocumentFragment, links = false): void {
  const doc = frag.ownerDocument;
  const mark = (el: Element, how: How, n: Named) => { el.setAttribute('data-wf', n.path); el.setAttribute('data-how', how); if (n.place) el.setAttribute('data-place', ''); if (n.dir) el.setAttribute('data-dir', ''); if (n.more) el.setAttribute('data-more', JSON.stringify(n.more)); };
  for (const img of frag.querySelectorAll('img')) {
    // (a picture by a path of the workspace: the address of the app has none like it, so nothing is fetched there; its words stand in its place until it is found)
    const src = img.getAttribute('src'); if (src === null || /^\s*(?:https?:|data:|blob:|\/\/)/i.test(src)) continue;
    const n = linkName(src); img.removeAttribute('src'); if (n) mark(img, 'image', n);
  }
  for (const a of frag.querySelectorAll('area[href]')) if (!ADDRESS.test(a.getAttribute('href')!)) a.removeAttribute('href');
  for (const a of frag.querySelectorAll('a')) {
    const href = a.getAttribute('href'); if (href !== null && ADDRESS.test(href)) continue;
    // a link that leads nowhere is not left one: its words stay, with the mark of the file or without
    const s = doc.createElement('span'); s.append(...a.childNodes); const n = href === null ? null : linkName(href);
    if (n) { mark(s, 'link', n); s.title = shownName(n.path, 400); } a.replaceWith(s);
  }
  if (links) return;
  for (const c of frag.querySelectorAll('code')) { if (c.closest('pre, a, [data-wf]')) continue; const n = codeName(c.textContent ?? ''); if (n) mark(c, 'code', n); }
  const texts: Text[] = []; const walk = doc.createTreeWalker(frag, NodeFilter.SHOW_TEXT);
  while (walk.nextNode()) { const x = walk.currentNode as Text; if (/[/~]|\]\(|\.[a-z\d]/i.test(x.data) && !x.parentElement?.closest('a, code, pre, .math, .mermaid-src, [data-wf]')) texts.push(x); }
  for (const x of texts) {
    const found = textNames(x.data, /^(?:STRONG|B|EM)$/.test(x.parentElement?.tagName ?? '') && x.parentElement!.childNodes.length === 1); if (!found.length) continue; const parts: (Node | string)[] = []; let at = 0;
    for (const f of found) {
      const s = doc.createElement('span'); s.textContent = f.label ?? x.data.slice(f.from, f.to); mark(s, f.label ? 'link' : 'text', f.name); if (f.label) s.title = shownName(f.name.path, 400);
      // (two readings of one path: the longer one around the shorter, and the one that is there is the one that is seen)
      let el = s; if (f.whole) { el = doc.createElement('span'); el.append(s, x.data.slice(f.to, f.whole.to)); mark(el, 'text', f.whole.name); }
      parts.push(x.data.slice(at, f.from), el); at = f.whole?.to ?? f.to;
    }
    x.replaceWith(...parts, x.data.slice(at));
  }
}
/** What a mark says, back as a name */
export const nameOf = ({ dataset: d }: HTMLElement): Name => ({ path: d.wf!, how: d.how as How, place: 'place' in d, dir: 'dir' in d, ...(d.more ? { more: JSON.parse(d.more) as string[] } : {}) });
