// "Blocks" (blocks): nine little fellows built of big square cells — a grid of 10 × 10 cells of 4 units over the 40 × 40
// box, so a cell is a whole number of pixels at 20 and 40 px. One flat tone of the bot's colour, no outline, no shading;
// the eyes are holes the page shows through, closed now and then by a lid of the body's tone. A creature is drawn from
// rows of cells, one path a part; what moves is in blok.css, by whole cells and in steps, as a sprite moves.
//
// Parts: `k-root` — the whole drawing (the general tricks turn it); `k-body` — the creature, its cells kept sharp
// (`crispEdges`); `b-main` — the body with its eyes and lids; `b-<part>` — a part a trick moves on its own (ears, legs,
// a hat …); `b-alt` — a frame of a trick (a raised arm, ears laid flat, a flower), shown only while the trick runs;
// `b-lid` — what a blink shows over an eye; `b-lit` — a lit eye on a screen, which a blink puts out; `b-seam` and
// `b-joint` — the strips under the cells that close the hairlines between paths (see `strips`).
import type { Hue } from '../bots';

export const BLOK_FACES = ['bkbunny', 'bkfrog', 'bkchick', 'bkbear', 'bkdino', 'bkmush', 'bkscreen', 'bkcactus', 'bkgnome'] as const;
type BlokFace = (typeof BLOK_FACES)[number];

const D = '#0a0c10';
const hex = (h: string) => [1, 3, 5].map((i) => parseInt(h.slice(i, i + 2), 16));
const mix = (a: string, b: string, t: number) => '#' + hex(a).map((v, i) => Math.round(v + (hex(b)[i] - v) * t).toString(16).padStart(2, '0')).join('');
/** the relative luminance of a colour, and the contrast of two (WCAG) */
const lum = (h: string) => hex(h).map((v) => (v /= 255) <= .04045 ? v / 12.92 : ((v + .055) / 1.055) ** 2.4).reduce((s, v, i) => s + v * [.2126, .7152, .0722][i], 0);
const contrast = (a: string, b: string) => { const x = lum(a), y = lum(b); return (Math.max(x, y) + .05) / (Math.min(x, y) + .05); };
const n = (v: number) => +v.toFixed(2);

/** A cell, in units of the box */
const C = 4;
/** Half the width of a strip laid under the meeting of two paths, and how far a cover reaches past the hole it closes */
const SEAM = .3, COVER = .6;

/** Rows of cells from row `y`: `.` nothing, `#` the body, `o` an eye — a hole and its lid, `*` a lit eye (a screen's),
 *  `a` the accent; a lower-case letter is a part in the body's tone, its upper case the same part in the accent. */
type Rows = {
  y?: number; r: readonly string[];
  /** the groups (`main` or the letter of a part) the frame stands on whenever it shows — visible and moving with it: the
   *  strips that close its meeting with them are drawn with the frame */
  on?: readonly string[];
  /** a frame laid over a hole of the body (a lit screen): it reaches COVER past the hole, sideways and up and down */
  cover?: boolean;
};
type Spec = {
  rows: readonly string[];
  /** the letters of the parts → their names (the group's class is `b-<name>`); drawn under the body, in this order */
  parts?: Readonly<Record<string, string>>;
  /** the frames of the trick → their cells; drawn over the body, hidden at rest */
  alt?: Readonly<Record<string, Rows>>;
  /** the tone of the accent: a pale one — the light face of the colour tinted by the body (spots, a beard; always inside
   *  the silhouette) — or a deep one (a pot, which is the silhouette's lower edge) */
  accent?: 'light' | 'dark';
  /** the letter of the part the eyes are on, when it is not the body (a head on a neck that nods) */
  eyesIn?: string;
  /** cells of parts drawn under the body, hidden by it at rest and in every pose of the trick: where a part that moves
   *  meets the body, it reaches on under it, so that no hairline opens between them as it moves */
  beneath?: readonly string[];
  /** a part → the group that carries the strips under its meeting with the body, moving with that group: where the two
   *  move together in part of the trick and the part then leaves while a frame covers its place (a hat, a pate) */
  bond?: Readonly<Record<string, string>>;
  /** the groups that neither move nor hide during the own trick (`main`, letters of parts) */
  fixed?: readonly string[];
  /** a shift of the whole drawing sideways, in units: a creature an odd number of cells wide stands half a cell over, so
   *  that it, and its eyes, are mirror-placed about the middle of the box and round alike at any size */
  dx?: number;
};

/** A cell of the drawing: its group (`main`, `lit`, the letter of a part) and its tone (body or accent); null — empty */
type Cell = { g: string; a: boolean } | null;
function cellOf(ch: string | undefined): Cell {
  if (!ch || ch === '.' || ch === 'o' || ch === '+') return null;
  if (ch === '#') return { g: 'main', a: false };
  if (ch === 'a') return { g: 'main', a: true };
  if (ch === '*') return { g: 'lit', a: false };
  return { g: ch.toLowerCase(), a: ch !== ch.toLowerCase() };
}
const same = (p: Cell, q: Cell) => !!p && !!q && p.g === q.g && p.a === q.a;

/** The cells of `rows` (from row `y0`) that `pick` takes, as one path of exact rectangles — a run of a row each */
function cells(rows: readonly string[], y0: number, dx: number, pick: (ch: string) => boolean): string {
  let d = '';
  rows.forEach((row, i) => {
    for (let x = 0; x < row.length;) {
      if (!pick(row[x])) { x++; continue; }
      let e = x; while (e < row.length && pick(row[e])) e++;
      d += `M${n(x * C + dx)} ${(y0 + i) * C}h${(e - x) * C}v${C}h${(x - e) * C}z`;
      x = e;
    }
  });
  return d;
}
/** A cover of the cells `pick` takes: each run reaching `r` past its cells sideways, and — as a second rectangle, so that
 *  no corner of a diagonal cell is touched — `r` up and down where the row above or below is not the cover's own */
function cover(rows: readonly string[], y0: number, dx: number, pick: (ch: string) => boolean, r: number): string {
  let d = '';
  rows.forEach((row, i) => {
    const y = (y0 + i) * C;
    for (let x = 0; x < row.length;) {
      if (!pick(row[x])) { x++; continue; }
      let e = x; while (e < row.length && pick(row[e])) e++;
      const w = (e - x) * C, up = [...row.slice(x, e)].some((_, k) => !pick(rows[i - 1]?.[x + k] ?? '.')) ? r : 0, down = [...row.slice(x, e)].some((_, k) => !pick(rows[i + 1]?.[x + k] ?? '.')) ? r : 0;
      d += `M${n(x * C + dx - r)} ${y}h${n(w + 2 * r)}v${C}h${n(-w - 2 * r)}z`;
      if (up || down) d += `M${n(x * C + dx)} ${n(y - up)}h${w}v${n(C + up + down)}h${-w}z`;
      x = e;
    }
  });
  return d;
}

/** The strips under the meetings of two paths. At a size where a cell is not a whole number of pixels (24, 32, 36, 96,
 *  104 px, a phone's 2× and 3×, a backdrop's 0.8) two paths that meet round apart and may leave a hairline; a strip
 *  2 × SEAM wide straddling the edge, drawn under both, fills it. Only between two filled cells, so nothing is painted
 *  outside the cells; along whole edges, never past their ends. The cells `mine` takes meet the cells `at` gives (a
 *  frame's own with the groups it stands on; or the drawing with itself, each meeting once); `layer` sorts each meeting:
 *  the key of the group to draw it in, or null — not drawn. */
function strips(rows: readonly string[], y0: number, dx: number, mine: (x: number, y: number) => Cell, at: (x: number, y: number) => Cell, layer: (p: Cell, q: Cell) => string | null): Map<string, string> {
  const edges = new Map<string, number[][]>(); // `layer|v|x` or `layer|h|y` → the spans [from, to] along that line
  const add = (k: string, from: number, to: number) => { const l = edges.get(k) ?? []; edges.set(k, l); l.push([from, to]); };
  const both = mine === at;
  rows.forEach((row, i) => {
    const y = y0 + i;
    for (let x = 0; x < row.length; x++) {
      const p = mine(x, y); if (!p) continue;
      for (const [ox, oy] of [[1, 0], [0, 1], [-1, 0], [0, -1]]) {
        if (both && (ox < 0 || oy < 0)) continue;
        const q = at(x + ox, y + oy);
        if (!q || same(p, q)) continue;
        const k = layer(p, q); if (!k) continue;
        if (ox) add(`${k}|v|${(ox > 0 ? x + 1 : x) * C}`, y * C, (y + 1) * C);
        else add(`${k}|h|${(oy > 0 ? y + 1 : y) * C}`, x * C, (x + 1) * C);
      }
    }
  });
  const out = new Map<string, string>();
  for (const [key, spans] of edges) {
    const [k, dir, at0] = key.split('|'), line = +at0;
    spans.sort((u, v) => u[0] - v[0]);
    const merged: number[][] = [];
    for (const s of spans) { const m = merged[merged.length - 1]; if (m && s[0] <= m[1]) m[1] = Math.max(m[1], s[1]); else merged.push([...s]); }
    const d = merged.map(([f, e]) => dir === 'v' ? `M${n(line + dx - SEAM)} ${f}h${2 * SEAM}v${e - f}h${-2 * SEAM}z` : `M${n(f + dx)} ${n(line - SEAM)}h${e - f}v${2 * SEAM}h${f - e}z`).join('');
    out.set(k, (out.get(k) ?? '') + d);
  }
  return out;
}
/** a path of cells, or of strips (`b-st`) */
const fill = (d: string | undefined, f: string, cls = '') => (d ? `<path${cls ? ` class="${cls}"` : ''} d="${d}" fill="${f}"/>` : '');

const S: Record<BlokFace, Spec> = {
  // two tall ears; its own trick — dips and drops one ear, then the other, and hops with both ears up tall
  bkbunny: {
    rows: ['...e..e...', '...e..e...', '...e..e...', '..######..', '..#o##o#..', '..######..', '.########.', '.########.', '..######..', '..ff..ff..'],
    parts: { e: 'ears', f: 'feet' }, fixed: ['f'],
    beneath: ['', '', '', '...e..e...', '', '', '', '', '..ff..ff..'],
    alt: { flopl: { y: 0, r: ['......e...', '......e...', 'eeee..e...'], on: ['main'] }, flopr: { y: 0, r: ['...e......', '...e......', '...e..eeee'], on: ['main'] }, tall: { y: -1, r: ['...e..e...', '...e..e...', '...e..e...', '...e..e...'], on: ['main'] } },
  },
  // wide and low, the eyes on bumps, a wide mouth; its own trick — crouches and leaps high, its legs stretched
  bkfrog: {
    rows: ['..........', '..........', '..........', '.###..###.', '.#o####o#.', '##########', '##......##', '##########', '.########.', 'll......ll'],
    parts: { l: 'legs' }, beneath: ['', '', '', '', '', '', '', '', '.ll....ll.'],
    // `knee` — the outer cells of the body as they come down onto the feet in the crouch, standing on the feet
    alt: { leap: { y: 9, r: ['.l......l.', '.l......l.', 'll......ll'], on: ['main'] }, knee: { y: 8, r: ['#........#'], on: ['l'] } },
  },
  // a round body, the beak to the side, a tuft, the tip of a wing, thin legs; its own trick — pecks the ground three times
  bkchick: {
    rows: ['...##.....', '....#.....', '...####...', '..######..', '..####o###', '.#######..', '########..', '.#######..', '..#####...', '...l..l...'],
    parts: { l: 'legs' }, fixed: ['l'], beneath: ['', '', '', '', '', '', '', '', '...l..l...'],
  },
  // round ears, a nose under the eyes, paws; its own trick — raises a paw and waves, rocking
  bkbear: {
    rows: ['.##....##.', '.########.', '.##o##o##.', '.########.', '.###..###.', '..######..', '.#######r.', '..######..', '..######..', '..##..##..'],
    parts: { r: 'arm' }, fixed: ['main', 'r'],
    alt: { up1: { y: 2, r: ['..........#', '..........#', '..........#', '..........#', '.........##'], on: ['main', 'r'] }, up2: { y: 2, r: ['...........#', '..........#.', '..........#.', '.........#..', '.........#..'], on: ['main', 'r'] } },
  },
  // a long neck, a small head, two plates along the back, a tail; its own trick — walks a step on, nods, walks back
  bkdino: {
    rows: ['.......nn.', '.......non', '.......nn.', '.......n..', '..#.#..n..', '.#######..', '########..', '#.######..', '..l....l..', '..ll...ll.'],
    parts: { l: 'legs', n: 'neck' }, eyesIn: 'n', fixed: ['main'], beneath: ['', '', '', '', '', '.......n..', '', '..l....l..'],
    alt: { strida: { y: 8, r: ['...l..l...', '..ll..ll..'], on: ['main'] }, stridb: { y: 8, r: ['.l......l.', '.ll.....ll'], on: ['main'] } },
  },
  // a wide cap with spots and the eyes under its rim, a ring on the stem, feet; its own trick — the cap bounces on its
  // stem, which stretches
  bkmush: {
    rows: ['...cccc...', '.cccCcccc.', 'ccccccccCc', 'cccoccoccc', '..######..', '...####...', '...####...', '...####...', '..######..', '..##..##..'],
    parts: { c: 'cap' }, accent: 'light', eyesIn: 'c', fixed: ['main'],
    alt: { neck1: { y: 3, r: ['...####...'], on: ['main'] }, neck2: { y: 2, r: ['...####...', '...####...'], on: ['main'] } },
  },
  // a little screen on a stand, a stalk on top; its own trick — a cursor blinks on the screen, types a line, the screen flashes
  bkscreen: {
    rows: ['.......#..', '.......#..', '.########.', '.#......#.', '.#.*..*.#.', '.#..ff..#.', '.########.', '....##....', '...####...', '..##..##..'],
    parts: { f: 'mouth' }, fixed: ['main'],
    alt: { cur: { y: 3, r: ['..#.......'] }, typed1: { y: 3, r: ['..##.#....'] }, typed2: { y: 3, r: ['..##.##...', '..#.#.....'] }, flash: { y: 3, r: ['..######..', '..######..', '..######..'], cover: true } },
  },
  // a narrow trunk five cells wide, two arms bent up at different heights, in a pot; its own trick — lifts its arms and a
  // flower opens on its top. Half a cell to the left, so that it stands in the middle and its eyes are mirror-placed.
  bkcactus: {
    rows: ['....###...', '...#####.r', '.r.#####.r', '.r.#o#o#rr', '.r.#####..', '.rr#####..', '...#####..', '...#####..', '..aaaaaaa.', '...aaaaa..'],
    parts: { r: 'arms' }, accent: 'dark', fixed: ['main'], dx: -2, beneath: ['', '', '', '.......r..', '', '...r......'],
    alt: { bud: { y: -1, r: ['.....#....'], on: ['main'] }, flower: { y: -3, r: ['.....#....', '....#.#...', '.....#....'], on: ['main'] } },
  },
  // a pointed hat in steps, its tip bent, the eyes under its brim, a pale beard pointing down, body all round it; its own
  // trick — throws the hat up, it turns over, and catches it. `pate` — the top of the head, bare while the hat is up (else
  // the eyes would open upwards into notches); `catch` — the hands raised to catch it.
  bkgnome: {
    rows: ['.....hh...', '....hhh...', '...hhhhh..', '.hhhhhhhh.', '..#o##o#..', '..######..', '.##aaaa##.', '..##aa##..', '..######..', '..ff..ff..'],
    parts: { h: 'hat', f: 'feet' }, accent: 'light', fixed: ['f'], bond: { h: 'main' }, beneath: ['', '', '', '', '', '', '', '', '..ff..ff..'],
    alt: { pate: { y: 3, r: ['..######..'], on: ['main'] }, catch: { y: 4, r: ['.#......#.', '.#......#.'], on: ['main'] } },
  },
};

/** The one tone of a body: the colour near its deep stop, its lightness pulled towards a band where it reads on a dark
 *  page and on a light one — a pastel deepened, a dark one lightened; a fifth of what lay outside the band is kept, so
 *  snow stays lighter than silver and coal darker than graphite. */
const BAND: [number, number] = [.13, .34], KEEP = .2;
function tone(c: Hue): string {
  let b = mix(c.from, c.to, .8);
  const l = lum(b), [lo, hi] = BAND;
  if (l > hi) { const want = hi + (l - hi) * KEEP, deep = mix(c.to, D, .5); for (let i = 0; i < 40 && lum(b) > want; i++) b = mix(b, deep, .06); }
  else if (l < lo) { const want = lo - (lo - l) * KEEP; for (let i = 0; i < 40 && lum(b) < want; i++) b = mix(b, c.from, .06); }
  return b;
}
/** The deep accent (a pot, the lower edge of the silhouette): the body darkened, but kept at 2.1 : 1 or more against the
 *  darkest page, so that coal's or plum's pot does not sink into it */
function deep(b: string): string {
  let k = .45, p = mix(b, D, k);
  while (k > .15 && contrast(p, D) < 2.1) { k -= .05; p = mix(b, D, k); }
  return p;
}

/** The inner markup of a block fellow over a 40 × 40 box. The drawing is the same at every size (`small` changes
 *  nothing): whole cells of 4 units read at 20 px as they are; there is no gradient, so `id` names nothing. */
export function svgBlok(face: string, c: Hue, _id: string, _small: boolean): string {
  const s = S[(face in S ? face : 'bkbunny') as BlokFace];
  const b = tone(c), acc = s.accent === 'dark' ? deep(b) : mix(c.face, b, .3), dx = s.dx ?? 0;
  const at = (x: number, y: number) => cellOf(s.rows[y]?.[x]);
  const fixed = new Set(s.fixed ?? []);
  // the strips of the drawing at rest: inside a group (a body and its accent) they move with it; between two groups that
  // never move or hide — `b-seam`, always there; between groups a trick moves apart — `b-joint`, hidden while it runs
  const bond = (p: Cell, q: Cell) => (q!.g === 'main' ? s.bond?.[p!.g] : p!.g === 'main' ? s.bond?.[q!.g] : undefined);
  const joints = strips(s.rows, 0, dx, at, at, (p, q) => (p!.g === q!.g ? p!.g : bond(p, q) ?? (fixed.has(p!.g) && fixed.has(q!.g) ? 'seam' : 'joint')));
  const of = (g: string, accent: boolean) => (x: string) => { const k = cellOf(x); return !!k && k.g === g && k.a === accent; };
  const group = (g: string) => `${fill(joints.get(g), b, 'b-st')}${fill(cells(s.rows, 0, dx, of(g, false)) + cells(s.beneath ?? [], 0, dx, (x) => x === g && g !== 'main'), b)}${fill(cells(s.rows, 0, dx, of(g, true)), acc)}`;
  const lids = fill(cover(s.rows, 0, dx, (x) => x === 'o', COVER), b, 'b-lid');
  const parts = Object.entries(s.parts ?? {}).map(([k, name]) => `<g class="b-${name}">${group(k)}${s.eyesIn === k ? lids : ''}</g>`).join('');
  const main = `<g class="b-main">${group('main')}${fill(cells(s.rows, 0, dx, (x) => x === '*'), b, 'b-lit')}${s.eyesIn ? '' : lids}</g>`;
  const alt = Object.entries(s.alt ?? {}).map(([name, { y = 0, r, on = [], cover: over }]) => {
    const own = (x: number, yy: number) => cellOf(r[yy - y]?.[x]);
    // the frame's meetings with the body cells of the groups it stands on: drawn with it, half over them, in their tone
    const under = (x: number, yy: number) => { const k = own(x, yy) ?? at(x, yy); return k && (own(x, yy) || (on.includes(k.g) && !k.a)) ? k : null; };
    const meet = strips(r, y, dx, own, under, () => 'on').get('on');
    const body = (x: string) => !!cellOf(x) && !cellOf(x)!.a;
    return `<g class="b-alt b-${name}">${fill(meet, b, 'b-st')}${fill(over ? cover(r, y, dx, body, COVER) : cells(r, y, dx, body), b)}${fill(cells(r, y, dx, (x) => !!cellOf(x)?.a), acc)}</g>`;
  }).join('');
  return `<g class="k-root"><g class="k-body" shape-rendering="crispEdges">${fill(joints.get('seam'), b, 'b-seam')}${fill(joints.get('joint'), b, 'b-joint')}${parts}${main}${alt}</g></g>`;
}
