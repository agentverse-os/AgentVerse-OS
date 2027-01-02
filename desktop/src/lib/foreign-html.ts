// Foreign HTML on the Desktop: the README of a catalog app (AppDetail.svelte, Markdown → HTML) and the article of a news-feed
// entry (Reader.svelte) are written by others, not by the owner. This mirrors the sanitizer of the "Agents" app
// (agents/ui/src/lib/Md.svelte): the two apps share no code, so a change there is made here too. Foreign text must not draw
// over the app, fetch anything but its pictures, or carry a link that is not an ordinary web or mail link:
//  - no inline style, no style element, no id, no name, no `for`, no data- attribute and no class at all: the Desktop's own
//    classes include full-screen fixed layers (.lightbox) and buttons, and nothing in the Desktop styles a class inside foreign
//    HTML — there is no code highlighting here (marked's `language-*` on a code block has no rule);
//  - no element that draws over the app or takes input (dialog, popover, invoker commands, a form and its controls), no frame
//    or plugin, nothing that changes how the page resolves or loads (base, link, meta), no SVG or MathML (the HTML profile);
//  - nothing that fetches by itself but a picture: no video, audio, srcset, sizes, background or poster. Unlike an agent's
//    message in "Agents" (there a remote picture is a way to carry data out, so it becomes a link), a README or an article is
//    what the owner chose to read: a picture from another site stays a picture, fetched without a Referer, lazily; its source
//    may be http(s), data:image/… or blob:, any other loses it;
//  - links go only to http(s) and mailto, in a new tab without the opener and the Referer; any other scheme loses its address.
// The box that shows the result wraps long words and scrolls what is wider than itself inside itself (overflow-wrap: anywhere;
// min-width: 0; overflow-x: auto — `.readme` in AppDetail, `.body` in Reader), and a picture is never wider than the box.
import DOMPurify from 'dompurify';

const PURIFY = {
  USE_PROFILES: { html: true }, ALLOW_DATA_ATTR: false,
  FORBID_TAGS: ['style', 'script', 'iframe', 'frame', 'frameset', 'object', 'embed', 'form', 'input', 'button', 'select', 'textarea', 'dialog', 'video', 'audio', 'source', 'track', 'picture', 'base', 'link', 'meta'],
  FORBID_ATTR: ['style', 'id', 'name', 'class', 'for', 'srcset', 'sizes', 'background', 'poster', 'popover', 'popovertarget', 'popovertargetaction', 'command', 'commandfor'],
};
const LINK_SCHEMES = ['http:', 'https:', 'mailto:'];
const urlOf = (s: string): URL | null => { try { return new URL(s, location.href); } catch { return null; } };
const web = (u: URL) => u.protocol === 'http:' || u.protocol === 'https:';
const imageSrc = (u: URL) => web(u) || u.protocol === 'blob:' || (u.protocol === 'data:' && /^image\//i.test(u.pathname));

/** Foreign HTML ready for {@html}, by the rule above. */
export function foreignHtml(raw: string): string {
  // the sanitizer's own inert document: nothing in it is fetched while the attributes below are set
  const frag = DOMPurify.sanitize(raw, { ...PURIFY, RETURN_DOM_FRAGMENT: true });
  if (!frag) return '';
  for (const a of frag.querySelectorAll('a[href], area[href]')) { const u = urlOf(a.getAttribute('href')!); if (!u || !LINK_SCHEMES.includes(u.protocol)) a.removeAttribute('href'); }
  for (const a of frag.querySelectorAll('a, area')) { a.setAttribute('target', '_blank'); a.setAttribute('rel', 'noopener noreferrer'); }
  for (const img of frag.querySelectorAll('img[src]')) {
    const u = urlOf(img.getAttribute('src')!);
    if (!u || !imageSrc(u)) { img.removeAttribute('src'); continue; }
    if (web(u)) { img.setAttribute('referrerpolicy', 'no-referrer'); img.setAttribute('loading', 'lazy'); img.setAttribute('decoding', 'async'); }
  }
  const box = frag.ownerDocument.createElement('div'); box.append(frag); return box.innerHTML;
}
