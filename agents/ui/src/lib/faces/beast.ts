// "Animals" — soft heads of animals whose silhouette is the avatar, as the soft creatures (bots.ts svgE), each with an
// unobtrusive move of its own. A head is drawn in the tones of the bot's colour, with the eyes of the soft set; the parts its
// own trick moves are groups with a `b-` class (faces/beast.css); `k-acc` is the place of an accessory (faces/dress.ts), and
// BEAST_ANCHOR says where a hat sits on each head and what does not fit it.
import type { Hue } from '../bots';
import type { HeadAnchor } from './dress';

/** The order is the service's (agents/src/bots.rs FACES: appended after the blocks) */
export const BEAST_FACES = ['btcat', 'btdog', 'btfox', 'btbunny', 'btbear', 'btpanda', 'btraccoon', 'btkoala', 'btlion', 'btfrog', 'btpenguin', 'btowl'] as const;
type BeastFace = (typeof BEAST_FACES)[number];

const D = '#0a0c10';
const INK = '#11141c';
const WARN = '#f2b84b';
const hex = (h: string) => [1, 3, 5].map((i) => parseInt(h.slice(i, i + 2), 16));
const mix = (a: string, b: string, t: number) => '#' + hex(a).map((v, i) => Math.round(v + (hex(b)[i] - v) * t).toString(16).padStart(2, '0')).join('');
const n = (v: number) => +v.toFixed(2);

/** The tones of a head, of the bot's colour: L — a light muzzle and inner parts, IN — the pink of an inner ear and a nose,
 *  DK / DK2 — dark parts (a fox's ear tips, a panda's patches), W — a panda's white, RIM — its rim on a light page */
type Tones = { L: string; IN: string; DK: string; DK2: string; W: string; RIM: string };

/** The eyes of the soft set: two dark ovals with a glint each; `gap` — from the left one to the right one */
function eyes(ex: number, ey: number, rx: number, ry: number, gap: number) {
  const e2 = n(ex + gap), h = (x: number) => `<circle cx="${n(x + rx * .38)}" cy="${n(ey - ry * .4)}" r="${n(rx * .38)}" fill="#fff"/>`;
  return `<g class="k-eyes"><g class="k-pup"><ellipse cx="${ex}" cy="${ey}" rx="${rx}" ry="${ry}" fill="${INK}"/><ellipse cx="${e2}" cy="${ey}" rx="${rx}" ry="${ry}" fill="${INK}"/>${h(ex)}${h(e2)}</g></g>`;
}
/** the right one of a pair: the left one drawn again, mirrored about the middle */
const mirror = (cls: string, inner: string) => `<g class="${cls}"><g transform="matrix(-1 0 0 1 40 0)">${inner}</g></g>`;
const smile = (y: number, w = 1.3) => `<path d="M20 ${n(y - .9)}v.9M20 ${y}q-${w} ${n(w * .95)}-${n(w * 1.9)}.3M20 ${y}q${w} ${n(w * .95)} ${n(w * 1.9)}.3" stroke="${INK}" stroke-width="1" fill="none" stroke-linecap="round"/>`;

/** A head over the 40 × 40 box: `F` — the fill of the head (the gradient of the colour), `t` — its tones. */
const B_HEAD: Record<BeastFace, (F: string, t: Tones) => string> = {
  // its own trick: crouches with its ears flat, wiggles and pounces
  btcat: (F, t) => {
    const ear = `<path d="M9.4 18 11.2 6.6 19 12.4z" fill="${F}" stroke="${F}" stroke-width="2.4" stroke-linejoin="round"/><path d="M11.9 15.1 12.7 9.9 16.6 12.8z" fill="${t.IN}"/>`;
    return `<g class="b-ear-l">${ear}</g>${mirror('b-ear-r', ear)}<ellipse cx="20" cy="22.8" rx="12.8" ry="11" fill="${F}"/><ellipse cx="20" cy="27.6" rx="5.8" ry="3.9" fill="${t.L}"/>
      <g class="b-whisk" stroke="${INK}" stroke-opacity=".42" stroke-width=".8" stroke-linecap="round" fill="none"><path d="M7.6 24.6l5.6.9M8 28.2l5.2-.7M32.4 24.6l-5.6.9M32 28.2l-5.2-.7"/></g>
      <path d="M18.5 25.3h3l-1.5 1.7z" fill="${t.IN}" stroke="${t.IN}" stroke-width=".6" stroke-linejoin="round"/>${smile(27.9, 1.25)}${eyes(15.4, 21.6, 1.8, 2.4, 9.2)}`;
  },
  // flaps its ears and sticks its tongue out, the head tilted
  btdog: (F, t) => {
    const ear = `<path d="M11.2 12.2c-4.4.2-6.4 6.6-5 12.2.6 2.2 3 2.4 4.2.4l3.8-8.6z" fill="${t.DK}"/>`;
    return `<rect x="8.8" y="10.8" width="22.4" height="22.6" rx="10.6" fill="${F}"/><ellipse cx="24.8" cy="19.8" rx="3.8" ry="3.4" fill="${t.DK}" opacity=".55"/><ellipse cx="20" cy="27.2" rx="6.8" ry="5" fill="${t.L}"/>
      <g class="b-tongue"><path d="M18.5 28.7h3v2.1a1.5 1.5 0 0 1-3 0z" fill="#ff8fa3"/></g><ellipse cx="20" cy="24.8" rx="2.4" ry="1.75" fill="${INK}"/>${smile(28.1, 1.5)}
      <g class="b-ear-l">${ear}</g>${mirror('b-ear-r', ear)}${eyes(15.6, 20.2, 1.8, 2.2, 8.8)}`;
  },
  // wags its tail, ears up, and hops
  btfox: (F, t) => {
    const ear = `<path d="M8.6 19.4 9.4 6.4 18 12z" fill="${F}" stroke="${F}" stroke-width="1.8" stroke-linejoin="round"/><path d="M10.9 15 11.3 9.6 15.3 12.3z" fill="${t.DK}"/>`;
    return `<g class="b-tail"><path d="M26.4 31.6c6.4-.8 10.2-6 9-12.6-.4-2.4-2.4-2.8-3.2.2-1 3.6-3.4 6.8-7.8 8.6z" fill="${F}"/><path d="M35.4 19.2c-.6-2-2-2.4-2.8-.4-.3.9-.6 1.8-1.1 2.6 1.6.4 3-.2 3.9-2.2z" fill="${t.L}"/></g>
      <g class="b-ear-l">${ear}</g>${mirror('b-ear-r', ear)}<path d="M8.2 17.6c0-4.6 5.1-6.8 11.8-6.8s11.8 2.2 11.8 6.8c0 6.8-5.5 15.8-11.8 15.8S8.2 24.4 8.2 17.6z" fill="${F}"/>
      <path d="M8.5 18.8c2.4 3 5.5 4.6 8.7 4.8l2.8 9.8c-5.5-.4-10.3-7.6-11.5-14.6zM31.5 18.8c-2.4 3-5.5 4.6-8.7 4.8L20 33.4c5.5-.4 10.3-7.6 11.5-14.6z" fill="${t.L}"/>
      <ellipse cx="20" cy="30.6" rx="1.8" ry="1.35" fill="${INK}"/>${eyes(15.4, 19.8, 1.6, 2.1, 9.2)}`;
  },
  // drops one ear, then the other, and jumps
  btbunny: (F, t) => {
    const ear = `<rect x="11.4" y="2.4" width="6.2" height="15.6" rx="3.1" fill="${F}"/><rect x="13.1" y="4.6" width="2.8" height="11" rx="1.4" fill="${t.IN}"/>`;
    return `<g class="b-ear-l">${ear}</g>${mirror('b-ear-r', ear)}<ellipse cx="20" cy="24.8" rx="11.8" ry="10.2" fill="${F}"/>
      <circle cx="12.6" cy="27.6" r="1.9" fill="${t.IN}" opacity=".6"/><circle cx="27.4" cy="27.6" r="1.9" fill="${t.IN}" opacity=".6"/>
      <path d="M18.7 26.3h2.6l-1.3 1.4z" fill="${t.IN}" stroke="${t.IN}" stroke-width=".5" stroke-linejoin="round"/><rect x="18.6" y="28.6" width="1.3" height="1.8" rx=".3" fill="#fff"/><rect x="20.1" y="28.6" width="1.3" height="1.8" rx=".3" fill="#fff"/>${smile(28.5, 1.2)}${eyes(15.6, 23.6, 1.8, 2.3, 8.8)}`;
  },
  // yawns: the eyes shut, the mouth opens (`b-yawn`, shown only then), an ear twitches
  btbear: (F, t) => {
    const ear = `<circle cx="11.2" cy="12" r="4.7" fill="${F}"/><circle cx="11.2" cy="12" r="2.3" fill="${t.L}"/>`;
    return `<g class="b-ear-l">${ear}</g>${mirror('b-ear-r', ear)}<ellipse cx="20" cy="22.8" rx="12.8" ry="11.4" fill="${F}"/><ellipse cx="20" cy="27.2" rx="5.6" ry="4.3" fill="${t.L}"/>
      <ellipse cx="20" cy="25.4" rx="2.1" ry="1.5" fill="${INK}"/><g class="b-smile">${smile(28, 1.4)}</g><g class="b-yawn"><ellipse cx="20" cy="29.2" rx="2.3" ry="2.7" fill="#5a2230"/><ellipse cx="20" cy="30.4" rx="1.4" ry="1" fill="#ff8fa3"/></g>${eyes(15.4, 21.2, 1.8, 2.3, 9.2)}`;
  },
  // plays peekaboo: the paws (`b-paws`, shown only then) come up over the eyes and go down — surprise
  btpanda: (F, t) => {
    const patch = `<ellipse cx="14.8" cy="21.6" rx="3.7" ry="4.5" transform="rotate(-24 14.8 21.6)" fill="${t.DK2}"/>`;
    return `<g class="b-ear-l"><circle cx="11" cy="12.2" r="4.5" fill="${t.DK2}"/></g>${mirror('b-ear-r', `<circle cx="11" cy="12.2" r="4.5" fill="${t.DK2}"/>`)}
      <ellipse cx="20" cy="22.8" rx="12.9" ry="11.3" fill="${t.W}" stroke="${t.RIM}" stroke-width="1"/>${patch}<g transform="matrix(-1 0 0 1 40 0)">${patch}</g>
      <g class="k-eyes"><ellipse cx="15.3" cy="21.4" rx="1.7" ry="2" fill="#fff"/><ellipse cx="24.7" cy="21.4" rx="1.7" ry="2" fill="#fff"/><g class="k-pup"><circle cx="15.5" cy="21.7" r="1.05" fill="${INK}"/><circle cx="24.9" cy="21.7" r="1.05" fill="${INK}"/></g></g>
      <ellipse cx="20" cy="26.2" rx="2.1" ry="1.5" fill="${INK}"/>${smile(28.6, 1.3)}
      <g class="b-paws"><ellipse cx="14.6" cy="37.4" rx="4.6" ry="3.6" fill="${t.DK2}"/><ellipse cx="25.4" cy="37.4" rx="4.6" ry="3.6" fill="${t.DK2}"/></g>`;
  },
  // looks round slyly, to one side and the other, and winks
  btraccoon: (F, t) => {
    const ear = `<path d="M9.2 17.2 10 7.2 17.4 11.4z" fill="${F}" stroke="${F}" stroke-width="2.4" stroke-linejoin="round"/><path d="M11.3 14.6 11.7 10.3 15 12.3z" fill="${t.DK2}"/>`;
    return `<g class="b-ear-l">${ear}</g>${mirror('b-ear-r', ear)}<ellipse cx="20" cy="22.8" rx="13.2" ry="10.9" fill="${F}"/>
      <path d="M10.4 16.9q4.2-2.6 8-.5M29.6 16.9q-4.2-2.6-8-.5" stroke="${t.L}" stroke-width="1.7" fill="none" stroke-linecap="round"/><path d="M20 12.2v3.6" stroke="${t.DK2}" stroke-width="1.8" stroke-linecap="round"/>
      <path d="M7.9 20.4c2.9-3.6 8.5-3.8 12.1-.5 3.6-3.3 9.2-3.1 12.1.5-.6 2.5-3.3 3.9-6.2 3.9-2.7 0-4.5-1.2-5.9-2.7-1.4 1.5-3.2 2.7-5.9 2.7-2.9 0-5.6-1.4-6.2-3.9z" fill="${t.DK2}"/>
      <ellipse cx="20" cy="27.6" rx="5.4" ry="3.9" fill="${t.L}"/><ellipse cx="20" cy="25.9" rx="1.9" ry="1.35" fill="${INK}"/>${smile(28.2, 1.2)}
      <g class="k-eyes"><g class="b-eye-l"><circle cx="15.3" cy="20.8" r="1.8" fill="#fff"/><g class="k-pup"><circle cx="15.5" cy="21" r=".95" fill="${INK}"/></g></g><g class="b-eye-r"><circle cx="24.7" cy="20.8" r="1.8" fill="#fff"/><g class="k-pup"><circle cx="24.9" cy="21" r=".95" fill="${INK}"/></g></g></g>`;
  },
  // flaps its big ears, the nose boops
  btkoala: (F, t) => {
    const ear = `<circle cx="9.4" cy="15" r="6.5" fill="${F}"/><circle cx="9.4" cy="15" r="3.7" fill="${t.L}"/>`;
    return `<g class="b-ear-l">${ear}</g>${mirror('b-ear-r', ear)}<ellipse cx="20" cy="22.9" rx="11.8" ry="10.9" fill="${F}"/>
      <g class="b-nose"><path d="M17.3 21.8c0-2.1 1.2-3.4 2.7-3.4s2.7 1.3 2.7 3.4v3.6c0 1.7-1.2 2.7-2.7 2.7s-2.7-1-2.7-2.7z" fill="${INK}"/><ellipse cx="19" cy="20.6" rx=".7" ry="1" fill="#fff" opacity=".35"/></g>
      <path d="M18.2 29.8q1.8 1 3.6 0" stroke="${INK}" stroke-width="1" fill="none" stroke-linecap="round"/>${eyes(14.4, 20.8, 1.4, 1.8, 11.2)}`;
  },
  // roars: the mane bristles, the mouth opens (`b-yawn`), the head shakes
  btlion: (F, t) => {
    let mane = `<circle cx="20" cy="21" r="12.6" fill="${t.DK}"/>`;
    for (let i = 0; i < 14; i++) { const a = (i / 14) * Math.PI * 2; mane += `<circle cx="${n(20 + 12.4 * Math.cos(a))}" cy="${n(21 + 12.4 * Math.sin(a))}" r="3.9" fill="${t.DK}"/>`; }
    return `<g class="b-mane">${mane}</g><circle cx="12.2" cy="13" r="3" fill="${F}"/><circle cx="27.8" cy="13" r="3" fill="${F}"/><circle cx="12.2" cy="13" r="1.4" fill="${t.L}"/><circle cx="27.8" cy="13" r="1.4" fill="${t.L}"/>
      <ellipse cx="20" cy="22" rx="9.4" ry="8.8" fill="${F}"/><ellipse cx="20" cy="25.8" rx="4.8" ry="3.5" fill="${t.L}"/><path d="M18.3 23.7h3.4l-1.7 1.9z" fill="${INK}" stroke="${INK}" stroke-width=".5" stroke-linejoin="round"/>
      <g class="b-smile">${smile(26.6, 1.2)}</g><g class="b-yawn"><ellipse cx="20" cy="27.8" rx="2.2" ry="2.2" fill="#5a2230"/><path d="M18.4 26.4l.5 1M21.6 26.4l-.5 1" stroke="#fff" stroke-width=".7" stroke-linecap="round"/></g>${eyes(16.2, 20.6, 1.45, 1.95, 7.6)}`;
  },
  // puffs out its throat twice, blinks one eye and the other, and jumps
  btfrog: (F, t) => {
    const eye = (x: number, cls: string) => `<g class="${cls}"><circle cx="${x}" cy="13.8" r="3.6" fill="#fff"/><g class="k-pup"><circle cx="${n(x + .3)}" cy="14.2" r="1.8" fill="${INK}"/><circle cx="${n(x + .9)}" cy="13.4" r=".6" fill="#fff"/></g></g>`;
    return `<circle cx="13" cy="13.8" r="5.6" fill="${F}"/><circle cx="27" cy="13.8" r="5.6" fill="${F}"/><ellipse cx="20" cy="24.4" rx="14.2" ry="9.8" fill="${F}"/>
      <g class="b-pouch"><ellipse cx="20" cy="31" rx="6.2" ry="3.3" fill="${t.L}"/></g><circle cx="10.4" cy="26.2" r="1.9" fill="${t.IN}" opacity=".5"/><circle cx="29.6" cy="26.2" r="1.9" fill="${t.IN}" opacity=".5"/>
      <circle cx="18.4" cy="21.4" r=".6" fill="${INK}"/><circle cx="21.6" cy="21.4" r=".6" fill="${INK}"/><path d="M11.2 25.4q8.8 6.4 17.6 0" stroke="${INK}" stroke-width="1.3" fill="none" stroke-linecap="round"/>
      <g class="k-eyes">${eye(13, 'b-eye-l')}${eye(27, 'b-eye-r')}</g>`;
  },
  // waddles side to side flapping its flippers
  btpenguin: (F, t) => {
    const flip = `<path d="M10.4 18.2c-3.2 2.6-4.6 6.8-3.8 10 2.4-.6 3.8-2.8 4.4-5.4z" fill="${t.DK2}"/>`;
    return `<g class="b-flip-l">${flip}</g>${mirror('b-flip-r', flip)}<path d="M20 5.4c7 0 10.8 6.6 10.8 14.8 0 8.6-4.6 14.8-10.8 14.8S9.2 28.8 9.2 20.2C9.2 12 13 5.4 20 5.4z" fill="${t.DK2}"/>
      <path d="M20 11.2c4.4 0 6.8 3.4 6.8 8.4 0 6.8-2.9 11.8-6.8 11.8s-6.8-5-6.8-11.8c0-5 2.4-8.4 6.8-8.4z" fill="${t.W}"/>
      <path d="M14.4 34.4h4.2l-1.6 1.6h-3.2zM21.4 34.4h4.2l.6 1.6H23z" fill="${WARN}"/><circle cx="14.6" cy="21.4" r="1.5" fill="${t.IN}" opacity=".55"/><circle cx="25.4" cy="21.4" r="1.5" fill="${t.IN}" opacity=".55"/>
      <path d="M18.1 20.3h3.8l-1.9 2.5z" fill="${WARN}" stroke="${WARN}" stroke-width=".6" stroke-linejoin="round"/>${eyes(16.7, 17.6, 1.3, 1.75, 6.6)}`;
  },
  // turns its face round to one side and the other (`b-face`), blinks, shrugs its wings
  btowl: (F, t) => {
    const wing = `<path d="M9.4 18.4c-2.6 2.8-3.4 7.8-2 11.8 1.9-.4 3.2-2.2 3.6-4.2z" fill="${t.DK}"/>`;
    return `<g class="b-wing-l">${wing}</g>${mirror('b-wing-r', wing)}<path d="M9 14.2c0-3.2 1.6-6.6 3.4-8.2 1.4 2 3 3.2 4.6 3.6h6c1.6-.4 3.2-1.6 4.6-3.6 1.8 1.6 3.4 5 3.4 8.2v9.4c0 6.6-5 11-11 11s-11-4.4-11-11z" fill="${F}"/>
      <ellipse cx="20" cy="27.4" rx="6.6" ry="6.2" fill="${t.L}"/><path d="M17.2 25.6l1 .8 1-.8M20.8 25.6l1 .8 1-.8M19 28.8l1 .8 1-.8" stroke="${t.DK}" stroke-width=".75" fill="none" stroke-linecap="round" stroke-linejoin="round"/>
      <g class="b-face"><circle cx="15.2" cy="17.4" r="4.5" fill="${t.L}"/><circle cx="24.8" cy="17.4" r="4.5" fill="${t.L}"/><path d="M18.8 20.6h2.4L20 23.2z" fill="${WARN}" stroke="${WARN}" stroke-width=".5" stroke-linejoin="round"/>${eyes(15.2, 17.6, 2.1, 2.3, 9.6)}</g>`;
  },
};

/** Where a hat sits on each head and where its eyes are (faces/dress.ts HeadAnchor); `no` — what does not fit it: a bunny's
 *  ears leave no room for a hat, a lion's mane none for headphones, a frog's eyes on top neither glasses nor a hat */
export const BEAST_ANCHOR: Record<BeastFace, HeadAnchor> = {
  btcat: { hx: 20, hy: 11.8, hw: 13, ey: 21.6, ex: 4.6 }, btdog: { hx: 20, hy: 10.8, hw: 14, ey: 20.2, ex: 4.4 }, btfox: { hx: 20, hy: 10.8, hw: 13, ey: 19.8, ex: 4.6 },
  btbunny: { hx: 20, hy: 14.6, hw: 12, ey: 23.6, ex: 4.4, no: ['cap', 'tophat', 'crown'] }, btbear: { hx: 20, hy: 11.4, hw: 14, ey: 21.2, ex: 4.6 }, btpanda: { hx: 20, hy: 11.5, hw: 14, ey: 21.4, ex: 4.7 },
  btraccoon: { hx: 20, hy: 11.9, hw: 14, ey: 20.8, ex: 4.7 }, btkoala: { hx: 20, hy: 12, hw: 13, ey: 20.8, ex: 5.6 }, btlion: { hx: 20, hy: 8.6, hw: 14, ey: 20.6, ex: 3.8, no: ['headphones'] },
  btfrog: { hx: 20, hy: 14.6, hw: 14, ey: 13.8, ex: 7, no: ['glasses', 'shades', 'headphones', 'cap', 'tophat'] }, btpenguin: { hx: 20, hy: 5.6, hw: 9, ey: 17.6, ex: 3.3, no: ['headphones'] }, btowl: { hx: 20, hy: 9.4, hw: 12, ey: 17.6, ex: 4.8, no: ['headphones'] },
};
/** the heads a glint of light falls on: where it lands on fur, not on an eye, an ear or a mane */
const B_GLINT = new Set<string>(['btcat', 'btdog', 'btfox', 'btbear', 'btkoala']);

/** The inner markup of an animal's head: `k-root` and `k-body` around it as the soft creatures have them, `k-acc` — the
 *  place of its accessory. */
export function svgBeast(face: string, c: Hue, id: string): string {
  const ch = (face in B_HEAD ? face : 'btcat') as BeastFace;
  const mid = mix(c.from, c.to, .3);
  const t: Tones = { L: mix(c.face, c.from, .28), IN: mix(c.from, '#ff9eb5', .5), DK: mix(c.to, D, .38), DK2: mix(c.to, D, .62), W: mix(c.face, c.from, .1), RIM: mix(c.to, '#ffffff', .2) };
  const hl = B_GLINT.has(ch) ? '<ellipse cx="13.4" cy="15.6" rx="1.3" ry="2.3" transform="rotate(32 13.4 15.6)" fill="#fff" opacity=".35"/>' : '';
  return `<defs><linearGradient id="${id}" x1="0" y1="6" x2="0" y2="36" gradientUnits="userSpaceOnUse"><stop offset="0" stop-color="${mid}"/><stop offset="1" stop-color="${c.to}"/></linearGradient></defs><g class="k-root"><g class="k-body">${B_HEAD[ch](`url(#${id})`, t)}${hl}<g class="k-acc"></g></g></g>`;
}
