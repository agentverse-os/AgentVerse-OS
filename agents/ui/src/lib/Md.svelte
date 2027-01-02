<script module lang="ts">
  // Markdown of agent answers and command output: marked (GFM — tables, code, lists) + DOMPurify; links open in a new tab.
  // TeX formulas (KaTeX) and mermaid diagrams — parsed at the marked token stage, rendered after insertion into the DOM; the
  // libraries load lazily as separate chunks on the first formula/diagram. The "⧉" button on code blocks.
  import { marked, Marked, type Tokens } from 'marked';
  import DOMPurify from 'dompurify';
  import { tick, untrack } from 'svelte';
  import { prefs } from './prefs.svelte';
  import { t } from './i18n';
  import { toast } from './toast.svelte';
  import { ICONS } from './icons';
  import type { Name } from './answerFiles';
  import { LINKS_TO_MARK, markNames, nameOf } from './answerMarks';

  const esc = (s: string) => s.replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;').replace(/"/g, '&quot;');
  // formulas: $$…$$ and \[…\] are blocks; $…$ and \(…\) are inline. Inline dollars are accepted only without spaces at the
  // boundaries and without a digit right after the closing $ ("$5 and $7" is not a formula).
  const mathBlock = {
    name: 'mathBlock', level: 'block' as const,
    start(src: string) { const m = /(^|\n)[ \t]*(\$\$|\\\[)/.exec(src); return m ? m.index + m[1].length : undefined; },
    tokenizer(src: string) {
      const m = /^[ \t]*\$\$[ \t]*\n?([\s\S]+?)\n?[ \t]*\$\$[ \t]*(?:\n+|$)/.exec(src) || /^[ \t]*\\\[[ \t]*\n?([\s\S]+?)\n?[ \t]*\\\][ \t]*(?:\n+|$)/.exec(src);
      if (m) return { type: 'mathBlock', raw: m[0], tex: m[1].trim() };
      return undefined;
    },
    renderer(tok: any) { return `<div class="math" data-tex="${esc(tok.tex)}" data-display="1">${esc(tok.tex)}</div>\n`; },
  };
  const mathInline = {
    name: 'mathInline', level: 'inline' as const,
    start(src: string) { const i = src.search(/\$|\\\(/); return i < 0 ? undefined : i; },
    tokenizer(src: string) {
      let m = /^\$\$([^\n]+?)\$\$/.exec(src);
      if (m) return { type: 'mathInline', raw: m[0], tex: m[1].trim(), display: true };
      m = /^\\\((.+?)\\\)/.exec(src);
      if (m) return { type: 'mathInline', raw: m[0], tex: m[1].trim(), display: false };
      m = /^\$(?!\s)((?:[^$\n\\]|\\.)+?)(?<!\s)\$(?!\d)/.exec(src);
      if (m) return { type: 'mathInline', raw: m[0], tex: m[1], display: false };
      return undefined;
    },
    renderer(tok: any) { return `<span class="math" data-tex="${esc(tok.tex)}"${tok.display ? ' data-display="1"' : ''}>${esc(tok.raw)}</span>`; },
  };
  marked.use({
    gfm: true, breaks: false, extensions: [mathBlock, mathInline],
    // the diagram source — only as text inside <pre><code>: in an attribute DOMPurify would cut it because of the `-->` arrows (looks like a
    // comment's `-->`)
    renderer: { code(tok: Tokens.Code): string | false { return tok.lang === 'mermaid' ? `<div class="mermaid-src"><pre><code class="language-mermaid">${esc(tok.text)}</code></pre></div>\n` : false; } } as any,
  });
  // A text read to be approved (`literal`: the plan of an agent, PlanText.svelte): every word of it is drawn, by a parser of its own. What Markdown takes away
  // stays as it is written: a tag and a comment (the sanitizer drops them), the address and the definition of a link, the dollars of a formula, `\`, `~`, `__`
  // and `*` of a path or a product — `*` is emphasis only before a word that begins there —, the mark of a task (the sanitizer drops the checkbox), whatever
  // stands by a block of code besides its language, a table with a row longer than its head — an unescaped `|` of a command: marked throws the rest of the row
  // away. A diagram stays its source: that is hidden until the picture is drawn, for good when the library does not load.
  const off = () => undefined;
  const cells = (row: string) => row.replace(/\\\\/g, '').trim().replace(/^\||(?<!\\)\|$/g, '').split(/(?<!\\)\|/).length;
  const literally = new Marked({
    gfm: true, breaks: false, renderer: { checkbox: ({ checked }) => (checked ? '[x]' : '[ ]') },
    tokenizer: {
      html: off, tag: off, def: off, link: off, escape: off, del: (src) => (src[1] === '~' ? false : undefined),
      emStrong: (src, _, before) => (/^(_|\*+[/.])/.test(src) || /[^\s(«"'—]/.test(before ?? '') ? undefined : false),
    },
    walkTokens: (k) => {
      if (k.type === 'table' && k.raw.split('\n').some(r => cells(r) > k.header.length)) Object.assign(k, { type: 'code', text: k.raw.trimEnd() });
      if (k.type === 'code' && /[^\w+#.-]/.test(k.lang ?? '')) k.text = `${k.lang}\n${k.text}`;
    },
  });
  // An agent's message is foreign text (path 4). The sanitizer keeps no inline style, no style element, no ids and no data-
  // attributes but the renderer's own, no element that draws over the app (dialog, popover, invoker commands), nothing that
  // fetches by itself (video, audio, srcset, background, poster), and only the classes the renderer itself writes: the app's
  // own classes include full-screen fixed layers (.sheet, .palette, .rename-scrim). marked writes table alignment as `align`,
  // not as a style, so nothing else needs one. Links go only to http(s) and mailto, in a new tab; a picture from another site
  // is never fetched by the page (a remote image tells its server who read the message and when, and the service's content
  // policy allows pictures only from its own address): it becomes a link that opens it in a new tab.
  const PURIFY = {
    USE_PROFILES: { html: true }, ALLOW_DATA_ATTR: false, ADD_ATTR: ['data-tex', 'data-display'],
    FORBID_TAGS: ['style', 'script', 'iframe', 'form', 'input', 'dialog', 'video', 'audio', 'source', 'track', 'picture'],
    FORBID_ATTR: ['style', 'id', 'name', 'srcset', 'background', 'poster', 'popover', 'popovertarget', 'popovertargetaction', 'command', 'commandfor'],
  };
  const OWN_CLASS = /^(language-[\w+#.-]+|math|mermaid-src)$/;
  const LINK_SCHEMES = ['http:', 'https:', 'mailto:'];
  const IMAGE_SCHEMES = ['http:', 'https:', 'data:', 'blob:'];
  const urlOf = (s: string): URL | null => { try { return new URL(s, location.href); } catch { return null; } };
  const remote = (u: URL) => (u.protocol === 'http:' || u.protocol === 'https:') && u.origin !== location.origin;
  function purify(raw: string, names: false | 'links' | 'all' = false): string { const frag = cleaned(raw, names), box = frag.ownerDocument.createElement('div'); box.append(frag); return box.innerHTML; }
  /** `names` — the names of files in it are marked (answerMarks.ts) */
  function cleaned(raw: string, names: false | 'links' | 'all'): DocumentFragment {
    const frag = DOMPurify.sanitize(raw, { ...PURIFY, ...(names ? { ALLOWED_URI_REGEXP: LINKS_TO_MARK } : {}), RETURN_DOM_FRAGMENT: true }) ?? document.implementation.createHTMLDocument('').createDocumentFragment();
    // the sanitizer's own inert document: nothing in it is fetched, so a remote picture is replaced before it can load
    const doc = frag.ownerDocument;
    for (const el of frag.querySelectorAll('[class]')) { const keep = el.getAttribute('class')!.split(/\s+/).filter(c => OWN_CLASS.test(c)); if (keep.length) el.setAttribute('class', keep.join(' ')); else el.removeAttribute('class'); }
    // (what is left of the links after it are addresses alone)
    if (names) markNames(frag, names === 'links');
    for (const a of frag.querySelectorAll('a[href], area[href]')) { const u = urlOf(a.getAttribute('href')!); if (!u || !LINK_SCHEMES.includes(u.protocol)) a.removeAttribute('href'); }
    for (const a of frag.querySelectorAll('a')) { a.setAttribute('target', '_blank'); a.setAttribute('rel', 'noopener noreferrer'); }
    for (const img of frag.querySelectorAll('img[src]')) {
      const u = urlOf(img.getAttribute('src')!);
      if (!u || !IMAGE_SCHEMES.includes(u.protocol)) { img.removeAttribute('src'); continue; }
      if (!remote(u)) continue;
      // a link to the picture, opened in a new tab without the opener and without a Referer; inside a link of the message
      // (a badge) a second link cannot nest, so there the label stays text and the message's link is the one to press
      const inLink = !!img.closest('a');
      const ph = doc.createElement(inLink ? 'span' : 'a'); ph.className = 'rimg'; ph.title = u.href;
      if (!inLink) { ph.setAttribute('href', u.href); ph.setAttribute('target', '_blank'); ph.setAttribute('rel', 'noopener noreferrer'); ph.setAttribute('referrerpolicy', 'no-referrer'); }
      ph.textContent = t('md.remoteImage', { host: u.host });
      img.replaceWith(ph);
    }
    // a block of code stands in a box of its own: its "⧉" (`enhanceInner`) has a place beside the code there. Made here and not after the text is on
    // the page: Svelte takes `{@html}` out from its first node to its last, and a node moved into a box would leave the box behind
    for (const pre of frag.querySelectorAll('pre')) { if (pre.closest('.mermaid-src')) continue; const w = doc.createElement('div'); w.className = 'codebox'; pre.replaceWith(w); w.append(pre); }
    return frag;
  }

  /** The files an answer names, read without drawing it: a file stands under the last answer of its turn that hands it over (answerLook.svelte.ts). Read once: each of the answers before asks it */
  export function namesIn(text: string): Name[] {
    let l = named.get(text); if (!l) { try { l = [...cleaned(marked.parse(text) as string, 'all').querySelectorAll<HTMLElement>('[data-wf]')].map(nameOf); } catch { l = []; } if (named.size > 300) named.clear(); named.set(text, l); } return l;
  }
  const named = new Map<string, Name[]>();

  const svgCache = new Map<string, string>();
  let seq = 0;
  let katexP: Promise<any> | null = null; let mermaidP: Promise<any> | null = null;
  const loadKatex = () => (katexP ??= Promise.all([import('katex'), import('katex/dist/katex.min.css')]).then(([k]) => k.default));
  const loadMermaid = () => (mermaidP ??= import('mermaid').then((m) => m.default));
  async function copy(text: string) {
    try { await navigator.clipboard.writeText(text); }
    catch { const ta = document.createElement('textarea'); ta.value = text; ta.style.position = 'fixed'; ta.style.opacity = '0'; document.body.appendChild(ta); ta.select(); try { document.execCommand('copy'); } catch {} ta.remove(); }
    toast(t('md.copied'));
  }
  /** TeX formulas: from data-tex, and if DOMPurify removed the attribute — from the node text
   *  without delimiters. */
  const texOf = (m: HTMLElement) => m.dataset.tex ?? (m.textContent ?? '').trim().replace(/^(\$\$|\$|\\\(|\\\[)/, '').replace(/(\$\$|\$|\\\)|\\\])$/, '').trim();
  const btn = (cls: string, title: string, label: string, on: () => void) => { const b = document.createElement('button'); b.type = 'button'; b.className = cls; b.title = title; b.textContent = label; b.onclick = (e) => { e.stopPropagation(); on(); }; return b; };

  /** …with the mark "copy" of the set for its label: the letter "⧉" is a blank square where a font lacks it (the scheme "Retro") */
  const withMark = (b: HTMLButtonElement) => { b.setAttribute('aria-label', b.title); b.innerHTML = `<svg class="i s" viewBox="0 0 24 24" aria-hidden="true">${ICONS.copy}</svg>`; return b; };

  /** The nearest scrollable ancestor: a chat stuck to the bottom is scrolled further after the asynchronous render (a diagram
   *  above the text). */
  function scrollParent(el: HTMLElement): HTMLElement | null {
    for (let p = el.parentElement; p; p = p.parentElement) { const o = getComputedStyle(p).overflowY; if ((o === 'auto' || o === 'scroll') && p.scrollHeight > p.clientHeight) return p; }
    return null;
  }
  /** The feed that says itself whether it follows its end (`data-following`: Chat.svelte, SimpleChat.svelte) and does now. A box inside of it that follows nothing
   *  (a plan) keeps the message to itself only while it scrolls. */
  function followed(el: HTMLElement): HTMLElement | null {
    for (let p = el.closest<HTMLElement>('[data-following]'); p; p = p.parentElement?.closest<HTMLElement>('[data-following]') ?? null) { if (p.dataset.following !== 'false') return p; if (p.scrollHeight > p.clientHeight) return null; }
    return null;
  }
  /** Finishing after the HTML insertion: formulas, copy buttons, diagrams (the latter — only for a finished message). */
  async function enhance(el: HTMLElement, theme: 'dark' | 'light', live: boolean) {
    // Only what is drawn late grows the message: formulas and diagrams. The button of a code block changes no height — its place is kept from the first (CSS
    // `.with-copy`) — and most messages have no more than that: nothing is measured for them. (Asked of every message of a feed right after its button was put in, the
    // browser had the styles of the whole page anew each time — a canvas of 34 chats did not answer for nine seconds when it opened.)
    if (!el.querySelector('.math:not([data-done]), .mermaid-src')) return enhanceInner(el, theme, live, () => {});
    // The asynchronous finishing must not cancel a jump to a request or reading history. Chats say explicitly whether the scroll follows the answer right
    // now — and are asked when the message has grown: as it is put in, a chat that opens is not at its end yet (with a diagram in its last answer it
    // stayed above it). For the other panels the position is re-checked.
    const told = !!el.closest('[data-following]'), sc = told ? null : scrollParent(el), atBottom = !!sc && sc.scrollHeight - sc.scrollTop - sc.clientHeight < 48;
    const restick = () => {
      if (!el.isConnected) return;
      if (told) { const feed = followed(el); if (feed) feed.scrollTop = feed.scrollHeight; return; }
      if (!atBottom || !sc || sc.scrollHeight - sc.scrollTop - sc.clientHeight >= 48) return;
      sc.scrollTop = sc.scrollHeight;
    };
    await enhanceInner(el, theme, live, restick);
    restick();
  }
  async function enhanceInner(el: HTMLElement, theme: 'dark' | 'light', live: boolean, restick: () => void) {
    const maths = el.querySelectorAll<HTMLElement>('.math:not([data-done])');
    if (maths.length) {
      const katex = await loadKatex();
      for (const m of maths) {
        if (!m.isConnected) continue;
        // the formula is foreign text: no \href or \htmlStyle (trust), every size it names is capped at 20em, and its macros
        // expand at most 300 times; negative sizes are not capped — the message's box clips what lands outside it (CSS .md)
        try { m.innerHTML = katex.renderToString(texOf(m), { displayMode: m.dataset.display === '1', throwOnError: false, output: 'html', trust: false, maxSize: 20, maxExpand: 300 }); } catch { /* the source text stays */ }
        m.dataset.done = '1';
      }
      restick();   // (at once: the diagrams below may have to wait for their library, and the feed grown by a formula would let go of its end meanwhile)
    }
    for (const box of el.querySelectorAll<HTMLElement>('.codebox:not([data-copy])')) {
      box.dataset.copy = '1';
      const pre = box.querySelector('pre'); if (!pre) continue;
      box.appendChild(withMark(btn('cp', t('md.copy'), '', () => copy(pre.querySelector('code')?.textContent ?? pre.textContent ?? ''))));
    }
    if (live) return;
    const diags = Array.from(el.querySelectorAll<HTMLElement>('.mermaid-src')).filter((d) => d.dataset.theme !== theme);
    if (!diags.length) return;
    const mermaid = await loadMermaid();
    mermaid.initialize({ startOnLoad: false, theme: theme === 'dark' ? 'dark' : 'default', securityLevel: 'strict', fontFamily: 'inherit' });
    for (const d of diags) {
      if (!d.isConnected) continue;
      const code = (d.querySelector('code')?.textContent ?? '').replace(/\n$/, ''); const key = theme + '\n' + code;
      let svg = svgCache.get(key); let err: string | null = null;
      if (!svg) {
        try { await mermaid.parse(code); const r = await mermaid.render(`mmd${++seq}x${Math.random().toString(36).slice(2, 8)}`, code); svg = r.svg; if (svgCache.size > 200) svgCache.clear(); svgCache.set(key, r.svg); }
        catch (e: any) { err = String(e?.message ?? e).split('\n').find((l: string) => l.trim()) ?? 'error'; }
      }
      d.dataset.theme = theme;
      let card = d.querySelector<HTMLElement>(':scope > .diagram');
      if (!card) {
        card = document.createElement('div'); card.className = 'diagram';
        const head = document.createElement('div'); head.className = 'dh';
        const title = document.createElement('span'); title.textContent = t('md.diagram');
        const sp = document.createElement('span'); sp.className = 'sp';
        head.append(title, sp, btn('tg', t('md.code'), t('md.code'), () => d.classList.toggle('src')), withMark(btn('cp2', t('md.copy'), '', () => copy(code))));
        const body = document.createElement('div'); body.className = 'dg';
        card.append(head, body); d.prepend(card);
      }
      const body = card.querySelector<HTMLElement>('.dg')!;
      card.querySelector('.derr')?.remove();
      if (svg) { body.innerHTML = svg; d.classList.remove('bad'); }
      else { body.innerHTML = ''; d.classList.add('src', 'bad'); const n = document.createElement('div'); n.className = 'derr'; n.textContent = t('md.diagramError', { msg: err ?? '' }); card.appendChild(n); }
      restick();
    }
  }
</script>

<script lang="ts">
  /** `names` — an answer of an agent in a workspace: the names of files in it are marked, and whoever shows it is given the box each time the words were drawn
   *  (Answer.svelte); null — they are only words there, and a link without an address none; none given — a text of any other kind, as it always was */
  let { text, inline = false, rich = true, live = false, literal = false, names }: { text: string; inline?: boolean; rich?: boolean; live?: boolean; literal?: boolean; names?: ((root: HTMLElement) => void) | null } = $props();
  let root = $state<HTMLElement | null>(null);
  const html = $derived.by(() => {
    const md = literal ? literally : marked;
    try { const raw = inline ? (md.parseInline(text) as string) : (md.parse(text) as string); return purify(raw, names === undefined ? false : names && !live ? 'all' : 'links'); }
    catch { return literal ? esc(text) : ''; }   // (nested deeper than the parser can go: not an empty box over "Allow")
  });
  $effect(() => { void html; const el = root; if (el) untrack(() => names?.(el)); });
  $effect(() => {
    // dependencies: html (a new DOM), theme (redraw the diagrams), live (finish the diagrams when the answer is done)
    void html; const theme = prefs.effective; const isLive = live; const el = root;
    if (!el || !rich) return;
    let cancelled = false;
    tick().then(() => { if (!cancelled) void enhance(el, theme, isLive); });
    return () => { cancelled = true; };
  });
</script>

<div class="md" class:with-copy={rich} bind:this={root}>{@html html}</div>

<style>
  /* what a message draws stays in its box: a formula can shift or smash a box out of its line (negative sizes are not
     capped), so paint beyond the box is clipped; `clip` changes no layout (no scroll container, no new formatting context),
     the margin keeps focus rings */
  .md { line-height: 1.5; overflow-wrap: anywhere; min-width: 0; overflow: clip; overflow-clip-margin: 4px; }
  .md :global(p) { margin: 0 0 8px; } .md :global(p:last-child) { margin-bottom: 0; }
  .md :global(h1), .md :global(h2), .md :global(h3), .md :global(h4) { margin: 10px 0 6px; line-height: 1.3; font-weight: 600; }
  .md :global(h1) { font-size: 15px; } .md :global(h2) { font-size: 14px; } .md :global(h3) { font-size: 13.5px; } .md :global(h4) { font-size: 13px; }
  .md :global(ul), .md :global(ol) { margin: 4px 0 8px; padding-left: 20px; } .md :global(li) { margin: 2px 0; }
  .md :global(code) { font-family: var(--mono); font-size: 12px; background: var(--bg-4); border: 1px solid var(--line-1); border-radius: 4px; padding: 1px 5px; }
  .md :global(pre) { position: relative; margin: 6px 0 8px; padding: 8px 10px; background: var(--bg-4); border: 1px solid var(--line-1); border-radius: var(--r-1); overflow: auto; max-width: 100%; }
  .md :global(pre code) { background: transparent; border: 0; padding: 0; white-space: pre; }
  /* the code and its "⧉" beside it: inside `pre` the button lay over the code — over 44 px of it under a finger — and went away with a long line that
     was scrolled */
  .md :global(.codebox) { position: relative; margin: 6px 0 8px; max-width: 100%; background: var(--bg-4); border: 1px solid var(--line-1); border-radius: var(--r-1); }
  .md :global(.codebox:last-child) { margin-bottom: 0; }
  .md :global(.codebox > pre) { margin: 0; border: 0; background: transparent; }
  /* (its place is there before the button is: a line that fits only without it would get a scrollbar as the button comes, and the feed would stand ten pixels above its end) */
  .md.with-copy :global(.codebox) { padding-right: 36px; }
  .md :global(.codebox > .cp) { position: absolute; top: 4px; right: 4px; width: 28px; height: 28px; padding: 0; font-size: 12px; line-height: 1; border-radius: 6px; background: transparent; border: 1px solid transparent; color: var(--fg-3); cursor: pointer; }
  .md :global(.codebox:hover > .cp), .md :global(.codebox > .cp:focus-visible) { background: var(--bg-3); border-color: var(--line-2); color: var(--fg-1); }
  @media (pointer: coarse) {
    .md :global(.codebox > .cp) { min-width: 28px !important; min-height: 28px !important; background: var(--bg-3); border-color: var(--line-2); color: var(--fg-2); }
    .md :global(.codebox > .cp::after) { content: ''; position: absolute; inset: -9px; }
  }
  .md :global(table) { display: block; width: max-content; max-width: 100%; overflow-x: auto; border-collapse: collapse; margin: 6px 0 8px; font-size: 12.5px; }
  .md :global(th), .md :global(td) { border: 1px solid var(--line-2); padding: 4px 8px; text-align: left; vertical-align: top; }
  .md :global(th) { background: var(--bg-3); font-weight: 600; }
  .md :global(blockquote) { margin: 6px 0; padding: 4px 10px; border-left: 3px solid var(--line-3); color: var(--fg-2); }
  .md :global(hr) { border: 0; border-top: 1px solid var(--line-2); margin: 8px 0; }
  .md :global(a) { color: var(--accent-text); text-decoration: underline; text-underline-offset: 2px; }
  .md :global(img) { max-width: 100%; border-radius: var(--r-1); }
  /* a picture from another site is a link to it, in the box of the old placeholder button; the host is foreign text and
     wraps anywhere */
  .md :global(.rimg) { display: inline-block; max-width: 100%; min-width: 0; padding: 3px 8px; font-size: 12px; line-height: 1.35; text-align: start; white-space: normal; overflow-wrap: anywhere; border: 1px dashed var(--line-2); border-radius: var(--r-1); background: var(--bg-3); color: var(--fg-2); text-decoration: none; vertical-align: middle; }
  .md :global(a.rimg:hover) { border-color: var(--line-3); }
  /* a finger-sized target on touch screens, as every button there (app.css), the label centred as in a button */
  @media (pointer: coarse) { .md :global(a.rimg) { display: inline-flex; align-items: center; min-height: 44px; } }
  .md :global(strong) { font-weight: 600; }
  /* formulas */
  .md :global(.math[data-display="1"]) { display: block; text-align: center; margin: 8px 0; overflow-x: auto; overflow-y: hidden; padding: 2px 0; }
  .md :global(.math:not([data-done])) { font-family: var(--mono); font-size: 12px; color: var(--fg-2); }
  .md :global(.katex-display) { margin: 0; }
  .md :global(.katex) { font-size: 1.08em; }
  /* diagrams */
  .md :global(.mermaid-src) { margin: 6px 0 8px; }
  .md :global(.mermaid-src:not(.src) > pre) { display: none; }
  .md :global(.mermaid-src.src > .diagram > .dg) { display: none; }
  .md :global(.mermaid-src > pre) { margin: 4px 0 0; }
  .md :global(.diagram) { border: 1px solid var(--line-1); border-radius: var(--r-1); background: var(--bg-4); padding: 6px 8px 8px; }
  .md :global(.diagram .dh) { display: flex; align-items: center; gap: 6px; font-size: 11.5px; color: var(--fg-2); margin-bottom: 4px; }
  .md :global(.diagram .dh .sp) { flex: 1; }
  .md :global(.diagram .dh button) { font-size: 11.5px; line-height: 1.2; padding: 2px 6px; border-radius: 4px; background: var(--bg-3); border: 1px solid var(--line-2); color: var(--fg-2); cursor: pointer; }
  .md :global(.diagram .dg) { overflow-x: auto; display: flex; justify-content: center; }
  .md :global(.diagram .dg svg) { max-width: 100%; height: auto; }
  .md :global(.diagram .derr) { color: var(--bad); font-size: 12px; margin-top: 4px; }
</style>
