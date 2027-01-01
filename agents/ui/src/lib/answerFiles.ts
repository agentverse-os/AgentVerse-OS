// The names of files in an answer of an agent, and which of those files are what the answer hands over. The rule alone, without the page: node can read it,
// its table of cases is answerFiles.cases.json.
//
// An answer names a file in four ways: by a Markdown link without a scheme (or with file://), by a path in backticks — in bold too, when all of it is one —, by an
// absolute or ~ path in its words, and by a plain word or a relative path that ends as a result does ("the report is saved in out/report.pdf"): so agents tell a
// person of a document. What is found here MAY be a file; whether it is there the workspace says (wsFolders.ts), which file a name means — answerWhere.ts. So the
// rule is generous where a wrong guess costs nothing — a name that the listing of the chat's folder answers, which is asked for once anyway: `origin/main`,
// `Next.js` — and strict where it would cost a request of its own.
import { SLASHED } from './i18n/said';

/** a link, backticks, plain words; a picture the answer shows by such a path (`![…](out/a.png)`) */
export type How = 'link' | 'code' | 'text' | 'image';
/** A name as a path: `/…`, `~/…`, or from a folder the page has to know (the chat's, one the answer names). `place` — it led into the file, to a line or a heading;
 *  `dir` — it was written as a folder, `out/`; `more` — it stands in plain words and may have begun earlier: its longer readings, the longest first ("Report for
 *  December.pdf" for `December.pdf`) */
export interface Named { path: string; place: boolean; dir: boolean; more?: string[] }
/** …and by which of the ways it was named */
export type Name = Named & { how: How };

const words = (s: string) => new Set(s.split(' '));
/** the last step of a path */
export const last = (path: string): string => path.split('/').filter(Boolean).pop() ?? '';
/** What a file is by the end of its name. `text` and `page` live among the sources of a project as well as they are handed over; `data` — made to be taken elsewhere */
export type Kind = 'picture' | 'sound' | 'video' | 'archive' | 'page' | 'doc' | 'table' | 'text' | 'installer' | 'data' | 'code' | 'other';
const RESULTS: [Kind, Set<string>][] = ([
  ['picture', 'png jpg jpeg gif webp avif bmp svg ico heic heif tif tiff psd eps xcf ai cdr fig sketch drawio vsdx excalidraw'], ['sound', 'mp3 wav ogg oga opus m4a flac aac aiff mid midi wma m3u'],
  ['video', 'mp4 mov mkv webm avi m4v mpg mpeg wmv 3gp'], ['archive', 'zip 7z rar tar gz tgz bz2 tbz2 xz txz zst lz4'], ['page', 'html htm mhtml'],
  ['doc', 'pdf doc docx docm odt rtf pages epub mobi azw3 fb2 djvu xps ppt pptx ppsx odp msg'], ['table', 'xls xlsx xlsm xlsb ods numbers csv tsv parquet feather'], ['text', 'md markdown txt'],
  ['installer', 'apk aab ipa exe msi msix dmg pkg deb rpm appimage flatpak snap iso img jar vsix crx xpi'],
  ['data', 'geojson kml kmz gpx ics vcf eml srt vtt ass sqlite sqlite3 db mdb accdb dbf ipynb h5 npy npz pkl onnx safetensors gguf bin hex stl step stp obj fbx 3mf glb gltf gcode dxf dwg blend ttf otf woff woff2 ovpn torrent patch diff'],
] as [Kind, string][]).map(([k, s]) => [k, words(s)]);
/** Sources and settings: named all the time by an agent at work */
const CODE = words('ts tsx mts cts js jsx mjs cjs json jsonc json5 jsonl ndjson vue svelte astro css scss sass less styl py pyi pyx rb rs go java kt kts scala groovy gradle c h cc cpp cxx hpp hh m mm swift cs fs vb php pl pm lua r jl dart ex exs erl hs elm clj cljs edn el ml mli nim zig v sv vhd sol asm s wat wasm '
  + 'sh bash zsh fish ps1 psm1 bat cmd yml yaml toml ini cfg conf config env properties xml xsl xsd plist sql graphql gql proto thrift prisma tf tfvars hcl nix cmake mk dockerfile lock sum mod log tex bib rst adoc tmpl tpl hbs ejs pug jinja j2 njk mdx service timer socket desktop rules pem crt cer key pub so dll dylib map bak example sample template');
/** …and the files of a project known by their whole name */
const NAMES = /^(?:(?:[Mm]ake|[Dd]ocker|Container|Jenkins|Proc|Gem|Rake|Vagrant|Brew|[Jj]ust|Caddy|Pip)file|LICEN[SC]E|COPYING|NOTICE|README|CHANGELOG|AUTHORS|CODEOWNERS|VERSION|\.(?:env|git\w+|npmrc|nvmrc|editorconfig|prettier\w*|eslint\w*|babelrc|dockerignore|bashrc|zshrc|profile|gitlab-ci)(?:\.[\w.-]+)?)$/;
/** the papers of a project: a report is .md or .txt too, these are its settings and its own reading */
const PAPERS = /^(?:readme|changelog|contributing|license|licence|copying|notice|code_of_conduct|security|authors|maintainers|claude(?:\.local)?|agents|gemini|memory|skill|requirements[\w-]*|constraints|cmakelists|robots|humans|llms(?:-full)?)(?:[._-][a-z-]{2,7})?\.(?:md|markdown|txt)$/i;

/** The end of a name, without its dot; '' — it has none that could be one (`v1.2.3`, `.env`, `2.5`) */
export const endOf = (name: string): string => /[^.]\.((?=\w*[a-z])[a-z0-9]{1,10})$/i.exec(name)?.[1].toLowerCase() ?? '';
export function kindOf(name: string): Kind { const e = endOf(name); return RESULTS.find(([, s]) => s.has(e))?.[0] ?? (CODE.has(e) || NAMES.test(name) || PAPERS.test(name) ? 'code' : 'other'); }
const known = (name: string) => kindOf(name) !== 'other';
/** …of a thing that is made to be taken, by its end: no source, no setting, nothing unknown */
export const isResult = (path: string): boolean => !/^(?:code|other)$/.test(kindOf(last(path)));

/** Longer than this nothing is a path of a file (PATH_MAX is 4096, a name of 255 bytes is the longest) */
const LONG = 1024;
/** `:12`, `:12:5`, `:12-40`, `#L12`, `#L12-L40`, `#L10C5`, `app.ts(12,5)`: a place in the file, no part of its name; `…md#heading` — too */
const PLACE = /(?::L?\d+(?:[:,.]\d+)*(?:[-–—]L?\d+(?:[:.]\d+)?)?|#L?\d+(?:[C:.]\d+)?(?:[-–—]L?\d+(?:[C:.]\d+)?)?|(?<=\.[a-z]\w{0,9})\(\d+(?:, ?\d+)?\)|(?<=\.[a-z][a-z\d]{0,9})#[^/#]*)$/i;
/** Never in a path an agent means: globs, templates, a regular expression, a path of Windows, `Vec::new`, "src/…/x" */
const NEVER = /[\\*?<>|`^{}\u0000-\u001f\u007f…]|\.{3}|\$\(|::/;
/** A command in backticks: its last word may well be a file, all of it is none */
const COMMAND = /^(?:\$|[\w.-]*(?:python|node|php|ruby|perl)[\d.]*|sudo|cat|cd|ls|cp|mv|rm|mkdir|touch|git|gh|npm|npx|pnpm|yarn|bun|bunx|deno|pip3?|uv|cargo|rustc|go|make|cmake|docker|podman|kubectl|bash|sh|zsh|curl|wget|open|xdg-open|code|vim?|nano|less|head|tail|e?grep|rg|sed|awk|find|tar|unzip|zip|chmod|chown|source|export|echo|pytest|java|ssh|scp|rsync|systemctl|ffmpeg|convert|magick|pandoc|diff|wc|du|df|import|from|const|let|return|new|await|SELECT|select)\s/;
/** A name in backticks its end alone speaks for (`Estimate, version 2.xlsx`, and `mv a.pdf b.pdf` as well): it is looked for where the chat stands, and nowhere
else */
export const doubtful = (path: string): boolean => COMMAND.test(path) || /[,;:]\s/.test(path);
const DOMAIN = /^(?:[\w-]+\.)+(?:com|org|net|io|dev|ru|ua|es|app|ai|co|me|info|edu|gov|cloud|site|online|tech|xyz|gg|sh|uk|de|fr|eu|su|local|рф)(?::\d+)?(?=\/|$)/iu;
/** Of the root a word of its own is a folder only when it is one of these: `/compact` is a command, `/users` a route */
const ROOTS = /^\/(?:app|bin|boot|data|etc|home|lib|media|mnt|opt|root|run|srv|tmp|usr|var|work|workspace)\/?$/;
/** …and these are routes of a service, whatever follows */
const ROUTES = /^\/(?:api|v\d+|rest|graphql|webhooks?|\.well-known)(?:\/|$)/i;
/** …and what is written with a stroke in every talk is no folder */
const PHRASES = new RegExp('^(?:n/a|and/or|w/o|y/n|yes/no|on/off|i/o|r/w|read/write|tcp/ip|ci/cd|ui/ux|ux/ui|a/b|true/false|client/server|he/she|s/he|' + SLASHED + ')$', 'i');

/** what a link, or a `file://`, writes as `%20`; a `%` of the name itself stays */
const decode = (s: string) => s.replace(/(?:%[\da-f]{2})+/gi, (m) => { try { return decodeURIComponent(m); } catch { return m; } });
/** no name is longer than 255 bytes: a hundred and thirty letters that are no Latin ones */
const tooLong = (step: string) => step.length > 255 || (step.length > 80 && new TextEncoder().encode(step).length > 255);
/** `.`, empty segments and `..` are resolved; null — it climbs out of the root or of home, or nothing is left of it */
export function tidy(p: string): string | null {
  const from = p.startsWith('~/') ? '~/' : p.startsWith('/') ? '/' : ''; const out: string[] = [];
  for (const s of p.slice(from.length).split('/')) {
    if (!s || s === '.') continue; if (tooLong(s)) return null;
    if (s !== '..') out.push(s); else if (out.length && out[out.length - 1] !== '..') out.pop(); else if (from) return null; else out.push(s);
  }
  return out.length && out[out.length - 1] !== '..' ? from + out.join('/') : null;
}
const PAIRS: Record<string, string> = { ')': '(', ']': '[', '}': '{', '»': '«', '”': '“', '’': '‘' };
const many = (s: string, c: string) => s.split(c).length - 1;
/** without what stands behind a path and is no part of it: the end of a sentence, a bracket that was opened before it */
function bare(s: string): string {
  for (;;) {
    const c = s[s.length - 1] ?? ''; const open = PAIRS[c];
    if (/[,;:!?…]/.test(c) || (c === '.' && !/(?:^|\/)\.{1,2}$/.test(s)) || (open && many(s, open) < many(s, c)) || (/["']/.test(c) && many(s, c) % 2)) s = s.slice(0, -1); else return s;
  }
}

function named(raw: string, how: How): Named | null {
  let s = raw.trim(); if (!s || s.length > LONG) return null;
  const quoted = /^(?:"([^"]+)"|'([^']+)'|«([^»]+)»|“([^”]+)”)$/.exec(s); if (quoted) s = quoted.slice(1).find(Boolean)!.trim();
  // (`sandbox:/…` and `computer:///…` — how the models of the chats with a workshop of their own were taught to hand a file over: the same absolute path)
  const file = /^(?:file|sandbox|computer):(?:\/\/(?:localhost)?)?(?=~?\/)/i.exec(s); if (file) s = s.slice(file[0].length);
  const link = how === 'link' || how === 'image'; let place = false;
  if (link || file) { const cut = s.replace(/[?#].*$/, ''); place = cut !== s && s[cut.length] === '#'; s = decode(cut); }
  s = bare(s); const line = PLACE.exec(s); if (line) { place = true; s = bare(s.slice(0, line.index)); }
  s = s.replace(/^(?:\$HOME|\$\{HOME\})(?=\/)/, '~');
  if (!s || NEVER.test(s) || /\p{Cs}/u.test(s) || s.startsWith('//')) return null;
  const own = /^~?\//.test(s), name = last(s);
  // (in backticks, with no folder before it, what ends as a result does is a name whatever it looks like: `new report.pdf`, `Report: totals.pdf` — the listing of
  // the chat's folder answers for it)
  const sure = how === 'code' && !s.includes('/') && isResult(name);
  // (devices; `~user/x`, `~1.2`; a folder of the root has a plain name: `/[a-z]+/i` is an expression, `s/a/b/g` one too; `$OUT/a.pdf`, `$lib/x`)
  if (/^(?:\/(?:dev|proc|sys)(?:\/|$)|~[^/]|~\/?$|[sy]\/.*\/[gimx]*$|\$\w+\/)/.test(s) || /^\/(?![\p{L}\p{N}_. -]+(?:\/|$))/u.test(s) || ROUTES.test(s) || PHRASES.test(s)) return null;
  if (!own) {
    // (a time, a ratio, a version, a date, an address with a mask; what has a scheme, or a port behind its host; the packages of npm)
    if (/^[\d.,:/-]+$/.test(s) || /^@[\w.-]+(?:\/|$)/.test(s) || (!sure && (link ? /^[a-z][a-z\d+.-]*:/i : /:/).test(s)) || (DOMAIN.test(s) && !(known(name) && !/\//.test(s) && how !== 'text'))) return null;
    if (!known(name) && /^(?:(?:application|audio|font|image|message|model|multipart|text|video)\/[\w.+-]+|(?:origin|upstream|refs|remotes)\/.*)$/.test(s)) return null;
  }
  if (!link) {
    if (/^(?:-|\w+=|this\.|(?:console|Math|logger)\.log$|process\.env$)/.test(s) || /\s--?\w|&&|\(\)|=>/.test(s) || (!sure && (/[,;]\s/.test(s) || COMMAND.test(s)))) return null;
    // (a name of several words is a file when its end says so. In backticks a word alone may have any end: `board.kicad_pcb` is one when it was made or lies there, and `foo.bar` of a program costs a look into a listing)
    if (/\s/.test(s) && !(known(name) || s.endsWith('/') || (own && how === 'code' && !/\s/.test(s.slice(0, s.indexOf('/', 2) + 1 || s.length))))) return null;
    if (!own && !s.includes('/') && !known(name) && !(how === 'code' && /[^.]\.[a-z]\w{0,15}$/i.test(s))) return null;
    if (/^\/[^/]+\/?$/.test(s) && !known(name) && !(how === 'code' && ROOTS.test(s))) return null;
    if (s.split('/').some((x) => many(x, '(') !== many(x, ')') || many(x, '[') !== many(x, ']'))) return null;
  }
  const path = tidy(s); return path && path !== '~' && path !== '/' ? { path, place, dir: s.endsWith('/') } : null;
}

/** The target of a link of an answer, as Markdown gives it. null — it is an address, a place on the page, or nothing: no file of the workspace */
export const linkName = (href: string): Named | null => (/^\s*(?:[?#]|\/\/)/.test(href) ? null : named(href, 'link'));
/** What stands between backticks, when all of it is a path */
export const codeName = (code: string): Named | null => named(code, 'code');

/** A path in plain words: from where to where it stands, and — a link whose target has a space, which Markdown leaves as it is written — what is to be read in its
 *  place. `whole` — the same path with the words after it, which may be the rest of its name ("/tmp/Report for December.pdf"): the workspace knows which of the
 *  two is there */
export interface InText { from: number; to: number; name: Named; label?: string; whole?: { to: number; name: Named } }
const CLOSE: Record<string, string> = { '«': '»', '“': '”', '„': '“', '"': '"', "'": "'", '‘': '’' };
/** A word, or a relative path, that ends as a result does. (Not after a sign that makes it the middle of an address or of a path) */
const PLAIN = new RegExp(`(?<![\\p{L}\\p{N}_./~@:\\\\-])(?:[\\p{L}\\p{N}_][\\p{L}\\p{N}_.-]*/)*[\\p{L}\\p{N}_][\\p{L}\\p{N}_.-]*\\.(?:${RESULTS.flatMap(([, ends]) => [...ends]).join('|')})(?![\\p{L}\\p{N}_/]|\\.[\\p{L}\\p{N}])`, 'giu');
/** …and its longer readings, the longest first: a name in plain words may have spaces, and where it begins the folder it lies in knows ("Made the document
 *  Commercial offer.docx"). So — with what is written together with it ("№5.docx"), with one word before it, two, … to the sentence's or the clause's
 *  beginning; and all that stands with it in quotes, or in bold (`alone`), whatever is in it ("Estimate, version 2.xlsx") */
function longerOf(text: string, from: number, to: number, past: number, alone: boolean): string[] {
  const out: string[] = [], add = (n: Named | null) => { if (n && !out.includes(n.path)) out.push(n.path); }; let at = from;
  for (let i = 0; i < 7; i++) {
    const w = (i ? /(?:^|[\s(«“„"‘'])([^\s~<>"«»“”„|*?`,;:!()[\]]*[^\s~<>"«»“”„|*?`,;:!()[\].…] )$/u : /()([^\s~<>"«»“”„|*?`,;:!()[\]/]+)$/u).exec(text.slice(Math.max(past, at - 80), at)), more = w?.[i ? 1 : 2] ?? '';
    if (i && (!more || /^[-–—]/.test(more))) break; at -= more.length; if (more) add(named(text.slice(at, to), 'text')); if (more.includes('/')) break;
  }
  const open = Object.keys(CLOSE).find((q) => CLOSE[q] === text[to] && text.lastIndexOf(q, from - 1) >= Math.max(past, from - 200)), all = open ? text.lastIndexOf(open, from - 1) + 1 : alone && bare(text).length === to ? 0 : from;
  if (all < from && !text.slice(all, to).includes('\n')) add(named(text.slice(all, to), 'code')); return out.reverse();
}
/** `alone` — all of the text stands in bold by itself: it may be one name */
export function textNames(text: string, alone = false): InText[] {
  const paths = pathsIn(text), out = [...paths]; if (!/\.[a-z\d]/i.test(text)) return out; let past = 0, k = 0;
  for (const m of text.matchAll(PLAIN)) {
    const from = m.index, to = from + m[0].length; for (; k < paths.length && paths[k].from < to; k++) past = Math.max(past, paths[k].whole?.to ?? paths[k].to); if (past > from) continue;
    const name = named(m[0], 'text'); if (name) { const more = longerOf(text, from, to, past, alone); out.push({ from, to, name: { ...name, place: /^(?::\d|#)/.test(text.slice(to, to + 2)), ...(more.length ? { more } : {}) } }); } past = to;
  }
  return out.sort((a, b) => a.from - b.from);
}
/** …the paths of their own: `/…`, `~/…`, `file:///…` */
function pathsIn(text: string): InText[] {
  const out: InText[] = []; if (!/[/~]|\]\(/.test(text)) return out; let past = 0;
  for (const m of text.matchAll(/\[([^[\]\n]{1,300})\]\(((?:[^()\n]|\([^()\n]*\)){1,1000})\)|(?:(?:file|sandbox|computer):(?:\/\/(?:localhost)?)?)?(?:~|\$HOME)?\/(?=[^\s/])/gu)) {
    const at = m.index; if (at < past) continue;
    if (m[2] !== undefined) {
      const name = /\s/.test(m[2].trim()) && !/^\s*[a-z][a-z\d+.-]*:\/\/(?!\/)/i.test(m[2]) ? linkName(m[2].trim().replace(/^<(.*)>$/, '$1').replace(/\s+"[^"]*"$/, '')) : null;
      if (name && (endOf(name.path) || name.dir)) { out.push({ from: at, to: at + m[0].length, name, label: m[1] }); past = at + m[0].length; }
      continue;
    }
    // (not after a letter, a digit or a mark that makes it the middle of something: `and/or`, `</div>`, `https://…`, `src/lib`)
    const before = text[at - 1] ?? ''; if (before && !/[\s([{«“„"'‘—–,;|]/.test(before)) continue;
    // in quotes it may have spaces, and ends with them; else with the first space
    const shut = CLOSE[before] ? text.indexOf(CLOSE[before], at) : -1; let name: Named | null = null; let to = at;
    if (shut > at && shut - at <= LONG && !text.slice(at, shut).includes('\n')) { name = named(text.slice(at, shut), 'text'); to = shut; }
    if (!name) {
      const end = /[\s<>"«»“”„|*?`]|[,;](?=[~/])/u.exec(text.slice(at, at + LONG)); const whole = text.slice(at, end ? at + end.index : at + LONG); const s = bare(whole);
      name = named(s, 'text'); to = at + s.length;
    }
    if (!name) continue; const whole = shut > at && to === shut ? null : longer(text, at, to, name); out.push({ from: at, to, name, ...(whole ? { whole } : {}) }); past = whole?.to ?? to;
  }
  return out;
}
/** …to the first of the next words that ends as a file does; a comma or a point between them ends the name */
function longer(text: string, at: number, to: number, short: Named): { to: number; name: Named } | null {
  if (short.dir || short.place || known(short.path.split('/').pop()!)) return null; let end = to;
  for (let i = 0; i < 7; i++) {
    const w = /^ [^\s/~<>"«»“”„|*?`][^\s<>"«»“”„|*?`]*/u.exec(text.slice(end)); if (!w) return null; const stop = end + bare(w[0]).length, name = named(text.slice(at, stop), 'text');
    if (name && known(name.path.split('/').pop()!)) return { to: stop, name }; if (bare(w[0]) !== w[0]) return null; end += w[0].length;
  }
  return null;
}

/** Where the agent works, by its calls (turnFiles.ts `trailOf`), the latest first: the files they name, the folders they ran in and the workers of a bot stand in, the commands and what they wrote back; `said` — the words of the chat: the
 *  agent's, the owner's, a worker's */
export interface Trail { files: readonly string[]; folders: readonly string[]; told: string; said: string }
/** Whether a text has the name by itself, with no folder before it: `clean.py data.csv out/data.csv` has `data.csv` so */
export function toldAlone(name: string, text: string): boolean {
  for (let i = text.indexOf(name), n = 0; i >= 0 && n < 100; i = text.indexOf(name, i + name.length), n++) if (!/[\p{L}\p{N}_./~@-]/u.test(text[i - 1] ?? '') && !/^(?:[\p{L}\p{N}_/-]|\.\w)/u.test(text.slice(i + name.length, i + name.length + 2))) return true;
  return false;
}
/** The paths a text has for a name: `out/report.pdf` of "Saved to out/report.pdf" for `report.pdf`. (What follows `https:` is none) */
export function pathsFor(name: string, text: string): string[] {
  const out = new Set<string>(); for (let i = text.indexOf(name), n = 0; i >= 0 && n < 100 && out.size < 3; i = text.indexOf(name, i + name.length), n++) { const to = i + name.length, up = /[^\s"'`=:()[\]|;&<>,«»\\]*$/.exec(text.slice(Math.max(0, i - 300), i))![0]; if (up.endsWith('/') && !up.startsWith('//') && !/[\p{L}\p{N}_-]/u.test(text[to] ?? '')) out.add(up + name); }
  return [...out];
}
/** A device and what the kernel tells are never asked of, however the way there is written: `../../dev/zero` */
const noDevice = (p: string | null): string | null => (p && !/^\/(?:dev|proc|sys)(?:\/|$)/.test(p) ? p : null);
/** Where a name leads: a path of its own — there alone; any other — from the folder of the chat. null — over the root, a device, or the folder is not known */
export const placeOf = (n: Pick<Named, 'path'>, dir: string): string | null => noDevice(/^~?\//.test(n.path) ? n.path : dir ? tidy(`${dir}/${n.path}`) : null);
/** …and where else, when nothing is there, the likeliest first. A chat stands in home as often as not and works in a project under it: its answers name files from
 *  there. So — the one file of the calls whose path ends so (`report.pdf` for …/out/report.pdf), the path a command, its answer or the words of the chat told;
 *  then from other folders: the one a file of the calls lies in as the name says (`src/b.ts` beside …/shop/src/a.ts), those the calls ran in, those the answer
 *  names (`said`: "all in `out/`: `report.pdf`, `data.csv`"); without the `a/` or `b/` of a diff. `bases` — those folders, to be read ahead */
export function elsewhere(n: Pick<Named, 'path'>, dir: string, trail: Trail, said: readonly string[]): { paths: string[]; bases: string[] } {
  if (/^(?:~?\/|\.\.\/)/.test(n.path)) return { paths: [], bases: [] }; const step = n.path.includes('/') ? `/${n.path.slice(0, n.path.indexOf('/'))}/` : '';
  const same = [...new Set(trail.files)].filter((f) => f.endsWith(`/${n.path}`)), beside = step ? trail.files.flatMap((f) => { const i = f.indexOf(step, f.startsWith(`${dir}/`) ? dir.length : 0); return i > 0 ? [f.slice(0, i)] : []; }) : [];
  const told = [...new Set([...pathsFor(n.path, trail.told), ...pathsFor(n.path, trail.said)])].flatMap((p) => (/^~?\//.test(p) ? [tidy(p)] : [dir, ...trail.folders].map((b) => (b ? tidy(`${b}/${p}`) : null))));
  const bases = [...new Set([...beside, ...trail.folders, ...said])].filter((b) => b !== dir).slice(0, 5), paths = [...(same.length === 1 ? same : []), ...told, ...bases.map((b) => tidy(`${b}/${n.path}`)), /^[ab]\/./.test(n.path) && dir ? tidy(`${dir}/${n.path.slice(2)}`) : null];
  return { paths: [...new Set(paths.filter((p): p is string => !!noDevice(p)))], bases };
}

// ---------- which of the files named are what the answer hands over

/** A file an answer names, found in the workspace. `linked` — by a link; `place` — wherever it is named, a place in it is meant; `drawn` — the answer shows it itself; `made` — it was made, or written whole, in the turn of the answer;
 *  `fixed` — a tool for edits alone changed it there; `shelf` — where it lies: among the tools (a hidden folder, packages), among the sources of a program with what they need (`tests/fixtures/invoice.pdf`, `public/hero.jpg`), among the papers and
 *  the pages of a project, '' — anywhere else */
export interface Seen { name: string; linked: boolean; place: boolean; drawn: boolean; made: boolean; fixed: boolean; shelf: 'tools' | 'sources' | 'project' | '' }
/** `path` as it is told from the chat's folder, or from home — a copy of a worker (.worktrees/…) is a folder of a chat as any other */
export function shelfOf(path: string, dir: string, home: string): Seen['shelf'] {
  const base = [dir, home].find((d) => d && path.startsWith(`${d}/`)) ?? '', up = path.slice(base.length).split('/').slice(0, -1); if (up.some((s) => /^(?:\.(?!worktrees$).+|node_modules|__pycache__|venv)$/.test(s))) return 'tools';
  return up.some((s) => /^(?:src|tests?|__tests__|specs?|fixtures|testdata|public|static|assets)$/i.test(s)) ? 'sources' : up.some((s) => /^(?:docs?|lib|app|templates?|components|pages|views|examples?)$/i.test(s)) ? 'project' : '';
}
/** the end of a source, in plain words. (`Next.js` is a product; one letter — `main.c`, "U.S." — says nothing there) */
const SOURCE = new RegExp(`[\\p{L}\\p{N}_-]\\.(?:${[...CODE].filter((e) => e.length > 1 && !/^(?:js|desktop|service|key|rules|log|example|sample|template)$/.test(e)).join('|')}|(?<!\\b(?:node|next|vue|nuxt|three|express|react|nest|chart|d3)\\.)js)(?![\\p{L}\\p{N}_])`, 'iu');
/** Whether an answer tells of the work on a program: it names a source, in backticks, by a link or in plain words */
export const ofWork = (names: readonly Pick<Named, 'path'>[], text: string): boolean => names.some((n) => kindOf(last(n.path)) === 'code') || SOURCE.test(text);

/** The files that stand as tiles under an answer. Results: documents, tables, pictures, sound, video, archives, pages, installers, data. What is a source or a
 *  setting is pressed in the words alone — an agent at work names them all the time — but for the one file the answer is about, made in this very turn, and what
 *  it hands over by a link: a link to a line, many links to sources, one to a source it has only corrected point into the work. What the turn has written stands
 *  first, what it was made of after it. `final` — the answer is the last word of its turn; before that ("Reading `sales.csv`…") only what the turn has written is
 *  told; `work` — the answer tells of the work on a program (`ofWork`) */
export function handed<T extends Seen>(files: readonly T[], final: boolean, work = ofWork(files.map((f) => ({ path: f.name })), '')): T[] {
  const kinds = new Map(files.map((f) => [f, kindOf(f.name)])), wrote = (f: T) => f.made || f.fixed;
  // a text, a page, a drawing is of the work too when it lies among the sources and the papers of the project — but for one the turn has made —, and where a line of it is meant; a page and a drawing corrected together with sources as well. A text
  // that is corrected at his word is handed over anew: a report has a second version, and a third
  const inside = (f: T) => kinds.get(f) === 'code' || f.shelf === 'tools' || PAPERS.test(f.name) || (/^(?:md|markdown|txt|html?|svg)$/.test(endOf(f.name)) && (f.place || (!f.made && (!!f.shelf || (f.fixed && work && /^(?:html?|svg)$/.test(endOf(f.name)))))));
  const links = files.filter((f) => f.linked && !f.place && inside(f)).length;
  return files.filter((f) => {
    if (f.drawn) return false; if (files.length === 1 && f.made) return true;
    const given = f.linked && !f.place;
    if (inside(f)) return given && (f.made || (final && links < 3 && (!f.fixed || (kinds.get(f) !== 'code' && !PAPERS.test(f.name)))));
    // (`tests/fixtures/invoice.pdf` of a talk about a bug)
    if (work && f.shelf === 'sources' && !f.made && !given) return false;
    return (wrote(f) || final) && (kinds.get(f) !== 'other' || given);
  }).sort((a, b) => Number(wrote(b)) - Number(wrote(a)));
}
/** Whether a name leads to the file by itself: from the folder of the chat, or it is the end of its path */
const leads = (n: Named, path: string, dir: string) => [n.path, ...(n.more ?? [])].some((p) => (/^~?\//.test(p) ? p === path || (p[0] === '~' && path.endsWith(p.slice(1))) : placeOf({ path: p }, dir) === path || path.endsWith(`/${p}`)));
/** A file stands once in a turn, under the last words that hand it over. Whether a later answer does, by its names and by the same rule: of what else it names nobody has asked yet, it is taken by its look. (Two files of one name are two: the
 *  path tells) */
export function givesWay(f: Seen & { path: string }, later: readonly Name[], dir: string, final: boolean, work: boolean): boolean {
  const mine = later.filter((n) => leads(n, f.path, dir)); if (!mine.length) return false; if (mine.some((n) => n.how === 'image')) return true;
  const rest = new Map(later.filter((n) => !mine.includes(n) && !n.dir && kindOf(last(n.path)) !== 'other').map((n) => [n.path, { ...f, path: n.path, name: last(n.path), linked: n.how === 'link', place: n.place, drawn: false, made: false, fixed: false, shelf: '' as const }]));
  return handed([{ ...f, linked: mine.some((n) => n.how === 'link'), place: mine.every((n) => n.place), drawn: false }, ...rest.values()], final, work).some((x) => x.path === f.path);
}

/** A name as it is shown: what turns the direction of the words round (`report\u202efdp.exe`) and a sign without a width are seen as "�", and of a very long one the beginning and the end — its end says what it is */
export function shownName(name: string, most = 64): string {
  const c = [...name.replace(/[\u0000-\u001f\u007f-\u009f\u061c\u200b\u200e\u200f\u2028-\u202e\u2060-\u206f\ufeff]/g, '\ufffd')]; return c.length > most ? `${c.slice(0, most - 24).join('')}…${c.slice(-20).join('')}` : c.join('');
}
