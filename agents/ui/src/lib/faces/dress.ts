// What a drawn avatar wears (the form's gallery, BotForm.svelte): a backdrop behind a character whose avatar is its bare silhouette
// and an accessory on a character that has a head. Both are drawn into the character's own markup, so that they follow
// every move of it: the backdrop is the first thing inside `k-root` (a somersault turns it with the body), the accessory
// takes the place a drawing keeps for it — `<g class="k-acc"></g>` inside the moving body, or `<g class="k-hat"></g>`
// for a hat when the top of the head is a part that moves on its own (a mushroom's cap). Where a hat would leave the box,
// the character is made a little smaller and set lower, so that the whole stays inside the avatar. Static markup, the
// tones of the bot's colour (bots.ts PALETTE) and a few fixed ones (a crown's gold, a bow's red).
import type { Hue } from '../bots';

export const BACKDROPS = ['none', 'circle', 'tile'] as const;
export type Backdrop = (typeof BACKDROPS)[number];
export const ACCESSORIES = ['none', 'glasses', 'shades', 'headphones', 'cap', 'tophat', 'crown', 'bow', 'halo'] as const;
export type Accessory = (typeof ACCESSORIES)[number];
/** A head as an accessory sees it, in the units of the 40 × 40 box: (hx, hy) — the middle of the top of the head, where a
 *  hat sits; hw — the width of the head there; ey — the height of the line of the eyes; ex — half the distance between the
 *  eyes (their middle is under hx). `no` — what does not sit on this head (a flame's tip takes no hat). */
export type HeadAnchor = { hx: number; hy: number; hw: number; ey: number; ex: number; no?: readonly Accessory[] };

const INK = '#11141c';
const hex = (h: string) => [1, 3, 5].map((i) => parseInt(h.slice(i, i + 2), 16));
const mix = (a: string, b: string, t: number) => '#' + hex(a).map((v, i) => Math.round(v + (hex(b)[i] - v) * t).toString(16).padStart(2, '0')).join('');
const n = (v: number) => +v.toFixed(2);
const clamp = (v: number, lo: number, hi: number) => Math.min(hi, Math.max(lo, v));
const GOLD = '#f6c945', GOLD_DK = '#a8740f', GOLD_HI = '#fff0b0';
const RED = '#ff6a8c', RED_DK = '#b8345a';

/** [left, top, right, bottom] */
type Box = [number, number, number, number];
/** An accessory drawn: its markup, the box it takes, whether it sits on the top of the head (a hat) */
type Piece = { svg: string; box: Box; top: boolean };

/** An accessory on a head. `small` — the avatar is 32 px or less: lines are heavier and the fine parts are left out;
 *  `tiny` — 20 px and less: what is drawn of lines (glasses, headphones) turns into specks there and is left out. */
function piece(x: Accessory, a: HeadAnchor, c: Hue, small: boolean, tiny: boolean): Piece | null {
  const { hx, hy, hw, ey, ex } = a;
  if (tiny && (x === 'glasses' || x === 'headphones')) return null;
  const line = small ? 1.35 : .95;
  switch (x) {
    case 'glasses': case 'shades': {
      // the lenses round the eyes; when the eyes stand close they touch
      const r = n(Math.min(clamp(ex * .9, 2.5, 3.7), Math.max(ex - .12, 2.3))), L = n(hx - ex), R = n(hx + ex), y = n(ey + .1);
      const gap = n(R - L - 2 * r);
      const bridge = gap > .25 ? `<path d="M${n(L + r)} ${n(y - .5)}q${n(gap / 2)} -1.1 ${gap} 0" fill="none" stroke="${INK}" stroke-width="${line}" stroke-linecap="round"/>` : '';
      const arms = `<path d="M${n(L - r + .1)} ${n(y - .6)}l-1.6 -.8M${n(R + r - .1)} ${n(y - .6)}l1.6 -.8" fill="none" stroke="${INK}" stroke-width="${line}" stroke-linecap="round"/>`;
      const box: Box = [L - r - 1.8, y - r - 1.2, R + r + 1.8, y + r + .6];
      if (x === 'glasses') return { svg: `<g fill="#fff" fill-opacity=".22" stroke="${INK}" stroke-width="${line}"><circle cx="${L}" cy="${y}" r="${r}"/><circle cx="${R}" cy="${y}" r="${r}"/></g>${bridge}${arms}`, box, top: false };
      // dark lenses, a little wider than high, flat on top; a glint on each
      const w = n(r * 1.12), h = n(r * 1.02), lens = (cx: number) => `<path d="M${n(cx - w)} ${n(y - h * .7)}h${n(2 * w)}v${n(h * .55)}a${w} ${n(h * 1.15)} 0 0 1 ${n(-2 * w)} 0z"/>`;
      const glint = small ? '' : `<path d="M${n(L - w * .45)} ${n(y - h * .3)}l${n(w * .5)} ${n(-h * .25)}M${n(R - w * .45)} ${n(y - h * .3)}l${n(w * .5)} ${n(-h * .25)}" stroke="#fff" stroke-opacity=".6" stroke-width=".6" stroke-linecap="round"/>`;
      return { svg: `${arms}<g fill="${INK}">${lens(L)}${lens(R)}</g>${gap > .25 ? `<path d="M${n(L + w)} ${n(y - h * .45)}H${n(R - w)}" stroke="${INK}" stroke-width="${line}"/>` : ''}${glint}`, box: [L - w - 1.8, y - h - 1.2, R + w + 1.8, y + h + .6], top: false };
    }
    case 'headphones': {
      // the band over the top of the head, the cups at its sides between the top and the eyes
      const side = n(Math.max(hw / 2 + .5, ex * 2.25)), y = n(ey - (ey - hy) * .42), L = n(hx - side), R = n(hx + side);
      // a dark band and light cups ringed dark: they read on a light body and a dark one
      const y0 = n(y - 1.8), apex = hy - 1.2, ctl = n((apex - .25 * y0) / .75);
      const cups = [L, R].map((x) => `<rect x="${n(x - 2)}" y="${n(y - 3.1)}" width="4" height="6.2" rx="1.9" fill="${c.face}" stroke="${INK}" stroke-width="${small ? 1.1 : .8}"/>${small ? '' : `<rect x="${n(x - .7)}" y="${n(y - 1.7)}" width="1.4" height="3.4" rx=".7" fill="${c.to}"/>`}`).join('');
      return { svg: `<path d="M${L} ${y0}C${L} ${ctl} ${R} ${ctl} ${R} ${y0}" fill="none" stroke="${INK}" stroke-width="${small ? 2.3 : 1.9}" stroke-linecap="round"/>${cups}`, box: [L - 2.4, apex - 1.2, R + 2.4, y + 3.4], top: true };
    }
    case 'cap': {
      // a cap pulled onto the head, its peak to the right
      const W = n(clamp(hw * 1.05, 9.5, 21)), H = n(W * .44), yb = n(hy + W * .17), x0 = n(hx - W / 2);
      const crown = mix(c.to, INK, .3), peak = mix(c.to, INK, .5);
      const seam = small ? '' : `<path d="M${hx} ${n(yb - H + .3)}v${n(H - .5)}" stroke="${c.hi}" stroke-opacity=".5" stroke-width=".55"/>`;
      return { svg: `<path d="M${x0} ${yb}a${n(W / 2)} ${H} 0 0 1 ${W} 0z" fill="${crown}"/>${seam}<circle cx="${hx}" cy="${n(yb - H)}" r="${n(Math.max(.75, W * .06))}" fill="${c.hi}"/><path d="M${n(hx - W * .1)} ${n(yb - .6)}h${n(W * .62)}q${n(W * .34)} 0 ${n(W * .4)} ${n(W * .1)}q${n(-W * .32)} ${n(W * .11)} ${n(-W * 1.02)} ${n(W * .05)}z" fill="${peak}"/>`, box: [x0 - .5, yb - H - 1, hx + W * .95, yb + W * .2], top: true };
    }
    case 'tophat': {
      // a tall dark hat on the top of the head, tilted a little; a band of the bot's colour
      const B = n(clamp(hw * 1.02, 9.5, 19)), C = n(B * .62), Hc = n(B * .62), yb = n(hy + .9), x0 = n(hx - C / 2);
      const rim = mix(c.from, '#ffffff', .35);
      return { svg: `<g transform="rotate(-8 ${hx} ${yb})" stroke="${rim}" stroke-opacity=".55" stroke-width=".55"><rect x="${x0}" y="${n(yb - 1 - Hc)}" width="${C}" height="${n(Hc + .4)}" rx=".8" fill="#1c202b"/><rect x="${x0}" y="${n(yb - 1 - Hc * .34)}" width="${C}" height="${n(Hc * .22)}" fill="${c.to}" stroke="none"/><rect x="${n(hx - B / 2)}" y="${n(yb - 1.3)}" width="${B}" height="1.8" rx=".9" fill="#1c202b"/></g>`, box: [hx - B / 2 - 1, yb - 1.6 - Hc - 1.4, hx + B / 2 + 1, yb + 1], top: true };
    }
    case 'crown': {
      // three points of gold, a stone of the bot's colour
      const W = n(clamp(hw * .82, 7.5, 15)), H = n(W * .6), yb = n(hy + 1.2), x0 = n(hx - W / 2), x1 = n(hx + W / 2), q = n(W / 4);
      const tips = small ? '' : [x0, hx, x1].map((x) => `<circle cx="${x}" cy="${n(yb - H)}" r=".75" fill="${GOLD_HI}" stroke="${GOLD_DK}" stroke-width=".45"/>`).join('');
      return { svg: `<path d="M${x0} ${yb}V${n(yb - H)}L${n(hx - q)} ${n(yb - H * .42)}L${hx} ${n(yb - H)}L${n(hx + q)} ${n(yb - H * .42)}L${x1} ${n(yb - H)}V${yb}z" fill="${GOLD}" stroke="${GOLD_DK}" stroke-width="${small ? .9 : .6}" stroke-linejoin="round"/>${tips}<circle cx="${hx}" cy="${n(yb - H * .2)}" r="${n(W * .09)}" fill="${c.to}" stroke="${GOLD_HI}" stroke-width=".35"/>`, box: [x0 - 1, yb - H - 1.2, x1 + 1, yb + .5], top: true };
    }
    case 'bow': {
      // a bow on the top of the head, to the right
      const s = n(clamp(hw * .3, 3.6, 6) / 4.4), bx = n(hx + Math.min(hw * .32, 6)), by = n(hy + 1.2);
      return { svg: `<g transform="translate(${bx} ${by}) rotate(-18) scale(${s})"><path d="M0 0C-1.3-2.4-5-2.7-5 .1c0 2.6 3.7 2.1 5-.1zM0 0c1.3-2.4 5-2.7 5 .1 0 2.6-3.7 2.1-5-.1z" fill="${RED}" stroke="${RED_DK}" stroke-width="${small ? 1 : .7}" stroke-linejoin="round"/><circle r="1.15" fill="${RED_DK}"/></g>`, box: [bx - 5.6 * s, by - 3.4 * s, bx + 5.6 * s, by + 3 * s], top: true };
    }
    case 'halo': {
      // a ring of gold floating over the head
      const rx = n(clamp(hw * .46, 4.4, 8)), ry = n(rx * .3), cy = n(hy - 2.4 - ry);
      return { svg: `<ellipse cx="${hx}" cy="${cy}" rx="${rx}" ry="${ry}" fill="none" stroke="${GOLD_DK}" stroke-width="${small ? 2.2 : 1.8}"/><ellipse cx="${hx}" cy="${cy}" rx="${rx}" ry="${ry}" fill="none" stroke="${GOLD}" stroke-width="${small ? 1.3 : 1}"/>`, box: [hx - rx - 1.2, cy - ry - 1.2, hx + rx + 1.2, cy + ry + 1.2], top: true };
    }
    default: return null;
  }
}

/** The backdrop behind a character: a quiet tint of its colour, the same on a dark page and a light one (it lets the page
 *  through). A sprite's is drawn in its own pixels — on the grid of 16 × 16 the sprite stands in the middle of. */
function backdrop(b: Backdrop, c: Hue, box: 12 | 40): string {
  if (b === 'none') return '';
  const tint = `fill="${c.from}" fill-opacity=".2" stroke="${c.from}" stroke-opacity=".38"`;
  if (box === 40) return b === 'circle' ? `<circle cx="20" cy="20" r="19.3" ${tint} stroke-width=".9"/>` : `<rect x=".6" y=".6" width="38.8" height="38.8" rx="10.6" ${tint} stroke-width=".9"/>`;
  // the grid's pixels: a disc or a square with its corners stepped
  const rows: [number, number][] = [];
  for (let y = 0; y < 16; y++) {
    if (b === 'circle') { const d = Math.abs(y + .5 - 8), w = Math.sqrt(Math.max(0, 64 - d * d)); const x0 = Math.round(8 - w); rows.push([x0, 16 - x0]); }
    else { const k = y === 0 || y === 15 ? 2 : y === 1 || y === 14 ? 1 : 0; rows.push([k, 16 - k]); }
  }
  const d = rows.map(([a, z], y) => `M${a} ${y}h${z - a}v1h${a - z}z`).join('');
  return `<g transform="scale(.75)"><path d="${d}" fill="${c.from}" fill-opacity=".22"/></g>`;
}

/** Where a character of a 40 × 40 box is at rest, roughly: an accessory's box is laid over it to see what leaves the avatar */
const CHAR: Box = [4, 4, 36, 36.5];
/** How a 40 × 40 drawing is set inside its dress: `translate(tx ty) scale(s)`, or nothing. Without a backdrop the character
 *  keeps its size and its feet unless a hat would leave the box; on a backdrop it is set smaller, in the middle of it. */
function place(acc: Box | null, b: Backdrop): string | null {
  const k: Box = acc ? [Math.min(CHAR[0], acc[0]), Math.min(CHAR[1], acc[1]), Math.max(CHAR[2], acc[2]), Math.max(CHAR[3], acc[3])] : CHAR;
  const F: Box = b === 'none' ? [.4, .4, 39.6, 39.6] : b === 'circle' ? [4.6, 4.2, 35.4, 35.8] : [3.8, 3.6, 36.2, 36.4];
  const s = Math.min(b === 'none' ? 1 : b === 'circle' ? .8 : .84, (F[2] - F[0]) / (k[2] - k[0]), (F[3] - F[1]) / (k[3] - k[1]));
  let tx = 20 - 20 * s, ty: number;
  if (b === 'none') { ty = k[3] - s * k[3]; if (s * k[1] + ty < F[1]) ty = F[1] - s * k[1]; }
  else ty = (F[1] + F[3]) / 2 - s * (k[1] + k[3]) / 2;
  if (s * k[0] + tx < F[0]) tx = F[0] - s * k[0];
  if (s * k[2] + tx > F[2]) tx = F[2] - s * k[2];
  return s === 1 && Math.abs(tx) < .01 && Math.abs(ty) < .01 ? null : `translate(${n(tx)} ${n(ty)}) scale(${n(s)})`;
}

const ROOT = /<g class="k-root"[^>]*>/;
/** `first` put first inside the drawing's `k-root`, and the rest of that group wrapped in a group of `transform` */
function intoRoot(svg: string, first: string, transform: string | null): string {
  const m = ROOT.exec(svg);
  if (!m) return svg;
  const open = m.index + m[0].length, tag = /<(\/?)g\b[^>]*?(\/?)>/g;
  let depth = 1, end = -1;
  tag.lastIndex = open;
  for (let t; (t = tag.exec(svg));) {
    if (t[1]) depth--; else if (!t[2]) depth++;
    if (!depth) { end = t.index; break; }
  }
  if (end < 0) return svg;
  const inner = svg.slice(open, end);
  return svg.slice(0, open) + first + (transform ? `<g transform="${transform}">${inner}</g>` : inner) + svg.slice(end);
}

const ACC_SLOT = '<g class="k-acc"></g>', HAT_SLOT = '<g class="k-hat"></g>';
export type DressOf = { box: 12 | 40; backdrop: Backdrop; accessory: Accessory; anchor?: HeadAnchor; c: Hue; small: boolean; tiny: boolean };
/** A character's markup (bots.ts faceMarkup) with its backdrop and accessory drawn in. What is given has already been
 *  checked to fit the character (bots.ts avatarMarkup); a drawing without the places for them is given back as it is. */
export function dress(svg: string, d: DressOf): string {
  let acc: Box | null = null;
  const p = d.accessory !== 'none' && d.anchor && d.box === 40 ? piece(d.accessory, d.anchor, d.c, d.small, d.tiny) : null;
  if (p) {
    const slot = p.top && svg.includes(HAT_SLOT) ? HAT_SLOT : ACC_SLOT;
    if (svg.includes(slot)) { svg = svg.replace(slot, `<g class="k-acc">${p.svg}</g>`); acc = p.box; }
  }
  if (d.box === 12) return d.backdrop === 'none' ? svg : intoRoot(svg, backdrop(d.backdrop, d.c, 12), 'translate(1.5 1.5) scale(.75)');
  return intoRoot(svg, backdrop(d.backdrop, d.c, 40), place(acc, d.backdrop));
}
