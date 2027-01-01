// "Signs" (signs): nine abstract marks, each a luminous figure on a dark rounded tile with a glow of the bot's colour —
// the living mark many agent products show instead of a face. The tile is the colour mixed deep into near-black, the mark
// is drawn in the light tones of the colour, the halo is made of gradients (no filter), so the dark tile carries the mark
// on the light theme too. Static markup over a 40 × 40 box; what moves is in sign.css.
//
// Parts: `k-root` — the whole tile (the general tricks turn it); `k-body` — the mark inside the tile, clipped to it;
// `sg-pulse` and `sg-glint` — a brighter halo and a glint across the tile, shown only for the set's small move (`pass`,
// the marks have no eyes); the rest are the parts a mark's own trick moves. Layers shown only during a move carry
// opacity 0 in the markup.
import type { Hue } from '../bots';

export const SIGN_FACES = ['sgspark', 'sgstar', 'sgorb', 'sgellipsis', 'sgwave', 'sgloop', 'sgcrystal', 'sgterm', 'sgpebble'] as const;
type SignFace = (typeof SIGN_FACES)[number];

const hex = (h: string) => [1, 3, 5].map((i) => parseInt(h.slice(i, i + 2), 16));
const mix = (a: string, b: string, t: number) => '#' + hex(a).map((v, i) => Math.round(v + (hex(b)[i] - v) * t).toString(16).padStart(2, '0')).join('');
const n = (v: number) => +v.toFixed(2);

/** A four-pointed star with straight edges: `rv` — the half-height, `rh` — the half-width, `w` — how far the waist keeps
 *  from the middle. */
const star4 = (x: number, y: number, rv: number, rh: number, w: number) =>
  `M${n(x)} ${n(y - rv)}L${n(x + w)} ${n(y - w)} ${n(x + rh)} ${n(y)} ${n(x + w)} ${n(y + w)} ${n(x)} ${n(y + rv)} ${n(x - w)} ${n(y + w)} ${n(x - rh)} ${n(y)} ${n(x - w)} ${n(y - w)}z`;

/* The figure of eight: eight cubic pieces from the crossing in the middle round the right lobe, then the left one. Drawn
   whole at rest; for its own trick the same line comes again in sixteen pieces that light up one after another. */
type P = [number, number];
const LOOP: [P, P, P, P][] = [
  [[20, 20], [22.6, 16.6], [25, 14.6], [27.4, 14.6]], [[27.4, 14.6], [30.6, 14.6], [32.6, 17], [32.6, 20]],
  [[32.6, 20], [32.6, 23], [30.6, 25.4], [27.4, 25.4]], [[27.4, 25.4], [25, 25.4], [22.6, 23.4], [20, 20]],
  [[20, 20], [17.4, 16.6], [15, 14.6], [12.6, 14.6]], [[12.6, 14.6], [9.4, 14.6], [7.4, 17], [7.4, 20]],
  [[7.4, 20], [7.4, 23], [9.4, 25.4], [12.6, 25.4]], [[12.6, 25.4], [15, 25.4], [17.4, 23.4], [20, 20]],
];
const mid = (a: P, b: P): P => [(a[0] + b[0]) / 2, (a[1] + b[1]) / 2];
const pt = (p: P) => `${n(p[0])} ${n(p[1])}`;
const LOOP_D = `M20 20${LOOP.map(([, c1, c2, e]) => `C${pt(c1)} ${pt(c2)} ${pt(e)}`).join('')}z`;
const LOOP_SEGS = LOOP.flatMap(([a, b, c, d]) => {
  const ab = mid(a, b), bc = mid(b, c), cd = mid(c, d), abc = mid(ab, bc), bcd = mid(bc, cd), m = mid(abc, bcd);
  return [`<path d="M${pt(a)}C${pt(ab)} ${pt(abc)} ${pt(m)}"/>`, `<path d="M${pt(m)}C${pt(bcd)} ${pt(cd)} ${pt(d)}"/>`];
}).join('');

/* The crystal: shards standing on a ground, each leaning `a` degrees about the middle of its base. A shard is its body
   (half-width `w`, `h` high) under a point (`cap` high), cut by a ridge a little right of its middle into four facets —
   the point's two (the lightest and a middle tone), the body's two (light and dark). `tone` — those four, in that order.
   It gives its facets and its outline (what the glint of the crystal's trick is clipped to); the lean is worked into the
   points, to a tenth of a unit. */
function shard(cx: number, by: number, w: number, h: number, cap: number, a: number, tone: string[]) {
  const r = (a * Math.PI) / 180, cos = Math.cos(r), sin = Math.sin(r);
  const at = (x: number, y: number) => `${+(cx + (x - cx) * cos - (y - by) * sin).toFixed(1)} ${+(by + (x - cx) * sin + (y - by) * cos).toFixed(1)}`;
  const rb = cx + w * .2, sy = by - h;
  const BL = at(cx - w, by), BR = at(cx + w, by), RB = at(rb, by), SL = at(cx - w, sy), SR = at(cx + w, sy), RS = at(rb, sy + cap * .28), T = at(cx + w * .1, sy - cap);
  const face = (ps: string[], fill: string) => `<path d="M${ps.join(' ')}z" fill="${fill}"/>`;
  return { facets: face([BL, SL, RS, RB], tone[1]) + face([RB, RS, SR, BR], tone[3]) + face([SL, T, RS], tone[0]) + face([RS, T, SR], tone[2]), outline: `<path d="M${[BL, SL, T, SR, BR].join(' ')}z"/>` };
}

/** The marks, inside `k-body`: `M` — the light gradient of a mark (the face tone at the top, the light colour below). */
const MARK: Record<SignFace, (c: Hue, id: string, M: string, small: boolean) => string> = {
  // eight rays round a bright core, long ones up, down and across, short ones between; each ray one gradient from the
  // core out
  sgspark: (c, id) => `<g class="sg-spin" stroke="url(#${id}r)" stroke-linecap="round">${[0, 45, 90, 135, 180, 225, 270, 315].map((a, i) => `<g${a ? ` transform="rotate(${a} 20 20)"` : ''}><path class="sg-ray" d="${i % 2 ? 'M20 14.9V11.2' : 'M20 14.4V6.8'}" stroke-width="${i % 2 ? 3 : 4}"/></g>`).join('')}</g><circle class="sg-core" cx="20" cy="20" r="2.4" fill="${c.face}"/>`,
  // a pair of four-pointed stars with straight edges, a tall one and a small one above it; at 32 px and less the small one
  // is drawn larger, so that the pair stays a pair at 20 px
  sgstar: (c, id, M, small) => `<path class="sg-main" d="${small ? star4(18.2, 22.4, 12, 8.4, 2.5) : star4(18.2, 22, 12.4, 8.6, 2.3)}" fill="${M}" stroke="${M}" stroke-width=".8" stroke-linejoin="round"/><path class="sg-twin" d="${small ? star4(29.2, 10.4, 5.6, 5.6, 1.7) : star4(29.6, 10.4, 4.6, 4.6, 1.3)}" fill="${c.face}"/>`,
  // a glowing dot: a soft ring of light, the bright dot, its gleam; two rings it sends out in its trick
  sgorb: (c, id) => `<circle cx="20" cy="20" r="9.8" fill="${c.hi}" opacity=".2"/><g class="sg-core"><circle cx="20" cy="20" r="6.8" fill="url(#${id}o)"/><ellipse cx="17.8" cy="17.5" rx="2.1" ry="1.3" transform="rotate(-38 17.8 17.5)" fill="#fff" opacity=".75"/></g><g fill="none" stroke="${c.hi}" stroke-width="1.5"><circle class="sg-ring1" cx="20" cy="20" r="7.6" opacity="0"/><circle class="sg-ring2" cx="20" cy="20" r="7.6" opacity="0"/></g>`,
  // three dots in a row — someone typing
  sgellipsis: (c, id, M) => `<g fill="${M}"><circle class="sg-d1" cx="11.2" cy="20" r="3.4"/><circle class="sg-d2" cx="20" cy="20" r="3.4"/><circle class="sg-d3" cx="28.8" cy="20" r="3.4"/></g>`,
  // five bars of a waveform about the middle line
  sgwave: (c, id, M) => `<g fill="${M}">${[[9.4, 4.4], [14.7, 8.4], [20, 11.2], [25.3, 6.8], [30.6, 3.8]].map(([x, h], i) => `<rect class="sg-b${i + 1}" x="${n(x - 1.65)}" y="${n(20 - h)}" width="3.3" height="${n(h * 2)}" rx="1.65"/>`).join('')}</g>`,
  // a figure of eight
  sgloop: (c, id) => `<g fill="none" stroke="url(#${id}l)" stroke-width="3.4" stroke-linecap="round"><path class="sg-full" d="${LOOP_D}"/><g class="sg-segs" opacity="0">${LOOP_SEGS}</g></g>`,
  // a crystal: three shards of different heights on a soft ground, the tall one in front; a glint, unseen, waits behind
  // their outline
  sgcrystal: (c, id) => {
    const tone = [c.face, mix(c.face, c.from, .5), c.from, mix(c.from, c.to, .6)];
    const l = shard(12.6, 31.8, 3.5, 8, 5, -17, tone), r = shard(27.6, 31.8, 3.1, 5.2, 4.2, 19, tone), m = shard(20.4, 31.6, 4.6, 15.5, 6.6, 4, tone);
    return `<clipPath id="${id}c">${l.outline}${r.outline}${m.outline}</clipPath><ellipse class="sg-shadow" cx="20" cy="32.4" rx="11" ry="1.6" fill="${c.hi}" opacity=".35"/><g class="sg-s1">${l.facets}</g><g class="sg-s3">${r.facets}</g><g class="sg-s2">${m.facets}</g><g clip-path="url(#${id}c)"><path class="sg-shine" d="M13 4h3.4L10.4 36H7z" fill="#fff" opacity="0"/></g>`;
  },
  // a prompt: a chevron and a block cursor; the three characters it types are there, unseen
  sgterm: (c) => `<g class="sg-line"><path d="M9 14.2 14.6 20 9 25.8" fill="none" stroke="${c.from}" stroke-width="3.2" stroke-linecap="round" stroke-linejoin="round"/><g fill="${c.from}"><rect class="sg-c1" x="17.6" y="19.4" width="3.4" height="7.2" rx="1.4" opacity="0"/><rect class="sg-c2" x="22.2" y="15.4" width="3.4" height="11.2" rx="1.4" opacity="0"/><rect class="sg-c3" x="26.8" y="19.4" width="3.4" height="7.2" rx="1.4" opacity="0"/></g><rect class="sg-cur" x="17.4" y="13.4" width="5" height="13.2" rx="1.3" fill="${c.face}"/></g>`,
  // a smooth pebble floating over its own shadow
  sgpebble: (c, id, M) => `<ellipse class="sg-shadow" cx="20" cy="31" rx="7.6" ry="1.8" fill="${c.hi}" opacity=".4"/><g class="sg-stone"><path d="M10.6 18.4c-.6-4.6 3.4-8.2 8.8-8.4 4.4-.2 7.8 1.4 9.4 3.8 1.5 2.3 1.1 5-1.2 6.8-2.3 1.8-5.6 2.7-9 2.7-4.2 0-7.6-1.7-8-4.9z" fill="${M}"/><ellipse cx="16.4" cy="13.6" rx="3.3" ry="1.3" transform="rotate(-16 16.4 13.6)" fill="#fff" opacity=".6"/></g>`,
};
/** how much larger a mark is drawn at 32 px and less (1.28 unless named): the wide and the high ones less, to keep off
 *  the edge of the tile in their tricks */
const SMALL: Partial<Record<SignFace, number>> = { sgspark: 1.2, sgstar: 1.1, sgloop: 1.16, sgcrystal: 1.2, sgterm: 1.2, sgpebble: 1.18 };
/** where the halo of each mark sits */
const HALO: Partial<Record<SignFace, [number, number]>> = { sgpebble: [20, 18], sgcrystal: [20, 21] };

/** The inner markup of a sign over a 40 × 40 box. `small` — 32 px and less: the mark is drawn larger (and the star's
 *  companion larger still), so the nine stay told apart at 20 px. */
export function svgSign(face: string, c: Hue, id: string, small: boolean): string {
  const f = (SIGN_FACES as readonly string[]).includes(face) ? (face as SignFace) : 'sgorb';
  const [hx, hy] = HALO[f] ?? [20, 20];
  const defs = `<defs><radialGradient id="${id}b" cx=".5" cy=".32" r=".78"><stop offset="0" stop-color="${mix(c.to, '#0a0d18', .72)}"/><stop offset="1" stop-color="${mix(c.to, '#05070c', .9)}"/></radialGradient>`
    + `<clipPath id="${id}k"><rect width="40" height="40" rx="11"/></clipPath>`
    + `<radialGradient id="${id}h"><stop offset="0" stop-color="${c.hi}" stop-opacity=".55"/><stop offset=".45" stop-color="${c.to}" stop-opacity=".22"/><stop offset="1" stop-color="${c.to}" stop-opacity="0"/></radialGradient>`
    + `<linearGradient id="${id}m" x1="0" y1="9" x2="0" y2="31" gradientUnits="userSpaceOnUse"><stop offset="0" stop-color="${c.face}"/><stop offset="1" stop-color="${c.from}"/></linearGradient>`
    + (f === 'sgspark' ? `<linearGradient id="${id}r" x1="0" y1="6" x2="0" y2="15" gradientUnits="userSpaceOnUse"><stop offset="0" stop-color="${c.from}"/><stop offset="1" stop-color="${c.face}"/></linearGradient>` : '')
    + (f === 'sgorb' ? `<radialGradient id="${id}o" cx=".42" cy=".38" r=".7"><stop offset="0" stop-color="#fff"/><stop offset=".5" stop-color="${c.face}"/><stop offset="1" stop-color="${c.from}"/></radialGradient>` : '')
    + (f === 'sgloop' ? `<linearGradient id="${id}l" x1="7" y1="0" x2="33" y2="0" gradientUnits="userSpaceOnUse"><stop offset="0" stop-color="${c.from}"/><stop offset=".5" stop-color="${c.face}"/><stop offset="1" stop-color="${c.from}"/></linearGradient>` : '')
    + `</defs>`;
  const mark = MARK[f](c, id, `url(#${id}m)`, small), k = SMALL[f] ?? 1.28;
  const body = small ? `<g transform="matrix(${k} 0 0 ${k} ${n(20 - 20 * k)} ${n(20 - 20 * k)})">${mark}</g>` : mark;
  return `${defs}<g class="k-root"><rect width="40" height="40" rx="11" fill="url(#${id}b)"/><g clip-path="url(#${id}k)"><circle cx="${hx}" cy="${hy}" r="16" fill="url(#${id}h)"/><circle class="sg-pulse" cx="${hx}" cy="${hy}" r="18" fill="url(#${id}h)" opacity="0"/><g class="k-body">${body}</g><g class="sg-glint" opacity="0"><path d="M3 -2h8L-1 42h-8z" fill="#fff" fill-opacity=".09"/><path d="M7 -2h2.6L-2.4 42H-5z" fill="#fff" fill-opacity=".22"/></g></g><rect x=".5" y=".5" width="39" height="39" rx="10.5" fill="none" stroke="${c.hi}" stroke-opacity=".26"/></g>`;
}
