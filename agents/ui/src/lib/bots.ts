// Workspace bots: the drawn avatars, the ready roles, what the service's refusals are about, the bot's tool calls and the
// events it is told about. The record and the routes are in api.ts; the list and the live state — in state.svelte.ts
// (`data.bots`, `data.botStatus`).
import { t } from './i18n';
import { told } from './api';
import { BOT_WORDS, RESULT_HEAD } from './i18n/said';
import type { Engine } from './api';
import { BACKDROPS, ACCESSORIES, dress, type Backdrop, type Accessory, type HeadAnchor } from './faces/dress';
export { BACKDROPS, ACCESSORIES, type Backdrop, type Accessory, type HeadAnchor };
import { SEA_FACES, svgSea } from './faces/sea';
import { SIGN_FACES, svgSign } from './faces/sign';
import { BLOK_FACES, svgBlok } from './faces/blok';
import { BEAST_FACES, BEAST_ANCHOR, svgBeast } from './faces/beast';

/** The drawn characters and the colours the service accepts (`face:<face>:<color>…`), in the sets of the form's gallery.
 *  `tile` — a light face on a rounded tile of the colour, `cosmos` — celestial bodies on a round sky, `pixel` — 12 × 12
 *  sprites in three tones, `soft` — soft creatures whose silhouette is the avatar. In files of their own in `faces/`:
 *  `sea` — sea creatures in a round water, `sign` — luminous marks on a dark tile, `blok` — blocky little fellows of one
 *  flat tone built of big square cells. `beast` — animals' heads whose silhouette is the avatar, each with a trick of
 *  its own. The order of the characters is the service's (agents/src/bots.rs). */
export const SETS = {
  tile: ['pilot', 'owl', 'cat', 'eye', 'visor', 'bear', 'fox', 'ghost'],
  cosmos: ['saturn', 'giant', 'moon', 'pulsar', 'galaxy', 'comet', 'hole', 'rocket', 'probe'],
  pixel: ['pxrobot', 'pxowl', 'pxghost', 'pxcat', 'pxalien', 'pxpenguin', 'pxknight', 'pxbat', 'pxbee'],
  soft: ['star', 'bean', 'cloud', 'flame', 'drop', 'sprout', 'shroom', 'jelly', 'parcel'],
  sea: SEA_FACES,
  sign: SIGN_FACES,
  blok: BLOK_FACES,
  beast: BEAST_FACES,
} as const;
export type FaceSet = keyof typeof SETS;
/** The sets in the order of the form's switch: the soft ones open for a new bot; then the animals, the sea creatures,
 *  the celestial bodies, the marks, then the blocks, the sprites and the tiles. */
export const SET_ORDER: readonly FaceSet[] = ['soft', 'beast', 'sea', 'cosmos', 'sign', 'blok', 'pixel', 'tile'];
/** The sets the form offers: the animals only when the service takes them — its health names `avatar_beasts`; a service of
 *  before would refuse to save such an avatar. Not known yet (`null`) is not taken for yes. An avatar of the set that a bot
 *  has already is drawn whatever the service says (`parseAvatar`). */
export const offeredSets = (beasts: boolean | null): readonly FaceSet[] => (beasts === true ? SET_ORDER : SET_ORDER.filter((s) => s !== 'beast'));
/** The characters appended after the blocks: the service appends them in the same order. */
export const FACES = [...SETS.tile, ...SETS.cosmos, ...SETS.pixel, ...SETS.soft, ...SETS.sea, ...SETS.sign, ...SETS.blok, ...SETS.beast] as const;
/** The colours in five palettes of six, in the order of the form: the first six as "Bright", then pastel, neon,
 *  earthy and monochrome ones. The ids are the service's (agents/src/bots.rs COLORS). */
export const PALETTES = [
  { id: 'bright', colors: ['blue', 'green', 'amber', 'pink', 'cyan', 'violet'] },
  { id: 'pastel', colors: ['rose', 'peach', 'lemon', 'mint', 'sky', 'lilac'] },
  { id: 'neon', colors: ['fuchsia', 'orange', 'lime', 'aqua', 'electric', 'ultra'] },
  { id: 'earth', colors: ['clay', 'ochre', 'olive', 'pine', 'slate', 'plum'] },
  { id: 'mono', colors: ['snow', 'silver', 'stone', 'steel', 'graphite', 'coal'] },
] as const;
export type Palette = (typeof PALETTES)[number]['id'];
export const COLORS = PALETTES.flatMap((p) => p.colors);
export type Face = (typeof FACES)[number];
export type Color = (typeof PALETTES)[number]['colors'][number];
type TileFace = (typeof SETS.tile)[number];
type CosmosFace = (typeof SETS.cosmos)[number];
type PixelFace = (typeof SETS.pixel)[number];
type SoftFace = (typeof SETS.soft)[number];
const SET_OF = new Map<string, FaceSet>(Object.entries(SETS).flatMap(([s, fs]) => fs.map(f => [f, s as FaceSet] as const)));
/** The set a character belongs to (`tile` for anything unknown). */
export const setOf = (face: string): FaceSet => SET_OF.get(face) ?? 'tile';

/** A colour: the two stops of the background, the light face drawn on it (a hint of the colour), the light accent of a
 *  feature (a visor's eyes, a muzzle, an inner ear). Every drawing takes its tones from these four, so a colour is tuned for
 *  all the sets on a dark page and a light one: `to` stays deep enough for the dark eyes and a light page, `face` light
 *  enough for a tile's face. */
export const PALETTE: Record<Color, { from: string; to: string; face: string; hi: string }> = {
  blue: { from: '#9dbcff', to: '#6b79ff', face: '#f4f7ff', hi: '#9dbcff' },
  green: { from: '#86e6c6', to: '#35a487', face: '#f2fffa', hi: '#86e6c6' },
  amber: { from: '#f8cf86', to: '#e3894c', face: '#fff7ea', hi: '#f8cf86' },
  pink: { from: '#f6a6c9', to: '#c85f9c', face: '#fff4fa', hi: '#f6a6c9' },
  cyan: { from: '#8fdcf2', to: '#3f8fc9', face: '#f1fbff', hi: '#8fdcf2' },
  violet: { from: '#c9b6ff', to: '#8460e8', face: '#f7f3ff', hi: '#c9b6ff' },
  // pastel: light and soft, deep enough at `to` for the eyes
  rose: { from: '#ffd6e5', to: '#e69ab9', face: '#fff9fb', hi: '#ffd6e5' },
  peach: { from: '#ffdcc2', to: '#eda57c', face: '#fffaf6', hi: '#ffdcc2' },
  lemon: { from: '#fff0a8', to: '#dcbf52', face: '#fffdf0', hi: '#fff0a8' },
  mint: { from: '#cdf5e1', to: '#86cfae', face: '#f6fffb', hi: '#cdf5e1' },
  sky: { from: '#d3e9ff', to: '#8cb9e8', face: '#f7fbff', hi: '#d3e9ff' },
  lilac: { from: '#e6dbff', to: '#ad98e6', face: '#fbf9ff', hi: '#e6dbff' },
  // neon: the colour at full strength, a hot light stop
  fuchsia: { from: '#ff8ee0', to: '#e8239c', face: '#fff1fa', hi: '#ff8ee0' },
  orange: { from: '#ffbd66', to: '#ff6a13', face: '#fff5ea', hi: '#ffbd66' },
  lime: { from: '#e2ff6e', to: '#84cc0a', face: '#fbffea', hi: '#e2ff6e' },
  aqua: { from: '#86fff1', to: '#00b8cc', face: '#efffff', hi: '#86fff1' },
  electric: { from: '#86b6ff', to: '#2457ff', face: '#eff5ff', hi: '#86b6ff' },
  ultra: { from: '#d896ff', to: '#8a2eff', face: '#f9f0ff', hi: '#d896ff' },
  // earthy: muted, of clay, ochre, leaves, stone and berries
  clay: { from: '#e8a589', to: '#b35b3d', face: '#fff4ef', hi: '#e8a589' },
  ochre: { from: '#ebc679', to: '#b3842a', face: '#fff9ec', hi: '#ebc679' },
  olive: { from: '#c9cd8e', to: '#7b843d', face: '#fafbef', hi: '#c9cd8e' },
  pine: { from: '#97c7a7', to: '#3e7a59', face: '#f1faf4', hi: '#97c7a7' },
  slate: { from: '#adbccd', to: '#5a6e86', face: '#f3f6fa', hi: '#adbccd' },
  plum: { from: '#d0a0bc', to: '#85456b', face: '#fbf2f7', hi: '#d0a0bc' },
  // monochrome: greys from snow to coal, a warm one and a cool one among them
  snow: { from: '#ffffff', to: '#c2c9d4', face: '#ffffff', hi: '#ffffff' },
  silver: { from: '#e7eaef', to: '#9ea5b2', face: '#fcfcfd', hi: '#e7eaef' },
  stone: { from: '#e0d7cc', to: '#998c7e', face: '#fcfaf7', hi: '#e0d7cc' },
  steel: { from: '#c4d0dd', to: '#6f8299', face: '#f5f8fb', hi: '#c4d0dd' },
  graphite: { from: '#aaaeb6', to: '#5d626c', face: '#f2f3f5', hi: '#aaaeb6' },
  coal: { from: '#9196a0', to: '#464a54', face: '#eceef1', hi: '#a3a8b2' },
};
export type Hue = (typeof PALETTE)[Color];

const D = '#0a0c10';
/** The features of a face over a 40 × 40 box: `F` — the face colour, `H` — the light accent. Static markup, no input of
 *  anyone goes in. The parts that move now and then (BotAvatar.svelte, avatarLife.ts) are groups with a class: `fa-eyes`
 *  — what a blink closes, `fa-pupils` — what a glance shifts, `fa-ear-l` / `fa-ear-r`, `fa-top` — the pilot's antenna.
 *  A group changes nothing in a still drawing. */
const FACE_SVG: Record<TileFace, (F: string, H: string) => string> = {
  pilot: (F) => `<g class="fa-top"><path d="M20 9v4" stroke="${D}" stroke-width="2" stroke-linecap="round"/><circle cx="20" cy="7.5" r="2.1" fill="${D}"/></g><rect x="9" y="13" width="22" height="18" rx="7" fill="${F}"/><g class="fa-eyes"><g class="fa-pupils"><circle cx="16" cy="21" r="2.4" fill="${D}"/><circle cx="24" cy="21" r="2.4" fill="${D}"/></g></g><path d="M16.5 26.3q3.5 2.6 7 0" stroke="${D}" stroke-width="1.6" fill="none" stroke-linecap="round"/>`,
  owl: (F) => `<rect x="7.5" y="10.5" width="25" height="21" rx="9.5" fill="${F}"/><g class="fa-eyes"><circle cx="15.3" cy="20" r="4.6" fill="none" stroke="${D}" stroke-width="1.8"/><circle cx="24.7" cy="20" r="4.6" fill="none" stroke="${D}" stroke-width="1.8"/><g class="fa-pupils"><circle cx="15.3" cy="20" r="1.6" fill="${D}"/><circle cx="24.7" cy="20" r="1.6" fill="${D}"/></g></g><path d="M18 27.5h4" stroke="${D}" stroke-width="1.6" stroke-linecap="round"/>`,
  cat: (F) => `<g class="fa-ear-l"><path d="M10 16l2.5-8 6 5z" fill="${F}"/></g><g class="fa-ear-r"><path d="M30 16l-2.5-8-6 5z" fill="${F}"/></g><rect x="9" y="12.5" width="22" height="19" rx="8" fill="${F}"/><g class="fa-eyes"><path d="M13.3 21.5q2.2-2.6 4.4 0M22.3 21.5q2.2-2.6 4.4 0" stroke="${D}" stroke-width="1.8" fill="none" stroke-linecap="round"/></g><path d="M18.4 26.4l1.6 1.3 1.6-1.3" stroke="${D}" stroke-width="1.5" fill="none" stroke-linecap="round" stroke-linejoin="round"/>`,
  eye: (F) => `<circle cx="20" cy="21" r="11" fill="${F}"/><g class="fa-eyes"><circle cx="20" cy="19.5" r="4.4" fill="none" stroke="${D}" stroke-width="1.8"/><g class="fa-pupils"><circle cx="20" cy="19.5" r="1.7" fill="${D}"/></g></g><path d="M16.5 27q3.5 2 7 0" stroke="${D}" stroke-width="1.6" fill="none" stroke-linecap="round"/>`,
  visor: (F, H) => `<rect x="8.5" y="11" width="23" height="20" rx="5" fill="${F}"/><rect x="11.5" y="16" width="17" height="6.5" rx="3.2" fill="${D}"/><g class="fa-eyes"><g class="fa-pupils"><circle cx="16" cy="19.2" r="1.3" fill="${H}"/><circle cx="24" cy="19.2" r="1.3" fill="${H}"/></g></g><path d="M17 27h6" stroke="${D}" stroke-width="1.6" stroke-linecap="round"/>`,
  bear: (F, H) => `<g class="fa-ear-l"><circle cx="12.2" cy="12.6" r="4.1" fill="${F}"/><circle cx="12.2" cy="12.6" r="1.8" fill="${H}"/></g><g class="fa-ear-r"><circle cx="27.8" cy="12.6" r="4.1" fill="${F}"/><circle cx="27.8" cy="12.6" r="1.8" fill="${H}"/></g><rect x="8.5" y="12" width="23" height="19.5" rx="9.5" fill="${F}"/><g class="fa-eyes"><g class="fa-pupils"><circle cx="15.6" cy="19.6" r="1.9" fill="${D}"/><circle cx="24.4" cy="19.6" r="1.9" fill="${D}"/></g></g><ellipse cx="20" cy="25.4" rx="4.8" ry="3.5" fill="${H}"/><path d="M18.5 24.1h3l-1.5 1.6z" fill="${D}" stroke="${D}" stroke-width="1" stroke-linejoin="round"/><path d="M20 25.9v1.3" stroke="${D}" stroke-width="1.3" stroke-linecap="round"/>`,
  fox: (F, H) => `<g class="fa-ear-l"><path d="M9 18 10.6 7.6 17.6 13z" fill="${F}" stroke="${F}" stroke-width="1.2" stroke-linejoin="round"/><path d="M11.4 14.4l.8-4.3 3.4 2.8z" fill="${H}"/></g><g class="fa-ear-r"><path d="M31 18 29.4 7.6 22.4 13z" fill="${F}" stroke="${F}" stroke-width="1.2" stroke-linejoin="round"/><path d="M28.6 14.4l-.8-4.3-3.4 2.8z" fill="${H}"/></g><path d="M8.5 16Q8.5 12 12.5 12h15q4 0 4 4v2.6q0 4.4-3.3 7.4l-4.9 4.2q-3.3 2.8-6.6 0l-4.9-4.2Q8.5 23 8.5 18.6z" fill="${F}"/><g class="fa-eyes"><path d="M13.4 19.8q2-1.7 4 .1M22.6 19.9q2-1.8 4-.1" stroke="${D}" stroke-width="1.8" fill="none" stroke-linecap="round"/></g><circle cx="20" cy="26" r="1.7" fill="${D}"/>`,
  ghost: (F) => `<path d="M9.5 31.5V19a10.5 10.5 0 0 1 21 0v12.5L27 28.9l-3.5 2.6L20 28.9l-3.5 2.6L13 28.9z" fill="${F}" stroke="${F}" stroke-width="1.2" stroke-linejoin="round"/><g class="fa-eyes"><g class="fa-pupils"><ellipse cx="16.2" cy="19.6" rx="1.9" ry="2.5" fill="${D}"/><ellipse cx="23.8" cy="19.6" rx="1.9" ry="2.5" fill="${D}"/></g></g><ellipse cx="20" cy="25" rx="1.5" ry="1.8" fill="${D}"/>`,
};

/* The drawings of three sets (svgC, svgD, svgE). Classes name the parts a move turns or shifts (BotAvatar.svelte):
   `k-root` — the whole drawing, turned about its middle by a somersault, a roll, a dance; `k-body` — a body that moves
   inside its sky; `k-eyes` / `k-pup` — what a blink closes and a glance shifts; the rest — a character's own parts.
   Layers that would only show a state (the orbit of a working body, the sleeping "z", the rim of a waiting one) are left
   out: the app shows the state by the mark in the corner. */
const WARN = '#f2b84b';
const hex = (h: string) => [1, 3, 5].map((i) => parseInt(h.slice(i, i + 2), 16));
const mix = (a: string, b: string, t: number) => '#' + hex(a).map((v, i) => Math.round(v + (hex(b)[i] - v) * t).toString(16).padStart(2, '0')).join('');
const n = (v: number) => +v.toFixed(2);

/* ---------- "Celestial": no faces, each on a round dark sky ---------- */
const C_BODY: Record<CosmosFace, (c: Hue, id: string, dk: string) => string> = {
  saturn: (c, id) => `<g class="c-ring"><g transform="rotate(-22 20 20)"><path d="M5 20a15 4.4 0 0 1 30 0" fill="none" stroke="${c.hi}" stroke-width="1.8" opacity=".55"/></g></g><circle cx="20" cy="20" r="8.4" fill="url(#${id}p)"/><circle cx="20" cy="20" r="8.4" fill="url(#${id}s)"/><g class="c-ring"><g transform="rotate(-22 20 20)"><path d="M5 20a15 4.4 0 0 0 30 0" fill="none" stroke="${c.hi}" stroke-width="1.8"/></g></g>`,
  giant: (c, id, dk) => `<clipPath id="${id}c"><circle cx="20" cy="20" r="11"/></clipPath><g clip-path="url(#${id}c)"><rect x="8" y="8" width="24" height="24" fill="${c.to}"/><g class="c-bands"><path d="M-6 12.8q6.5-1.7 13 0t13 0 13 0 13 0 13 0 13 0" stroke="${c.from}" stroke-width="2.6" fill="none"/><path d="M-6 17.4q6.5 1.5 13 0t13 0 13 0 13 0 13 0 13 0" stroke="${c.face}" stroke-width="1.4" opacity=".7" fill="none"/><path d="M-6 22.2q6.5-1.6 13 0t13 0 13 0 13 0 13 0 13 0" stroke="${c.from}" stroke-width="3.2" fill="none"/><path d="M-6 27.8q6.5 1.4 13 0t13 0 13 0 13 0 13 0 13 0" stroke="${dk}" stroke-width="2.2" opacity=".75" fill="none"/><ellipse cx="24.4" cy="22.4" rx="2.6" ry="1.5" fill="${dk}"/><ellipse cx="50.4" cy="22.4" rx="2.6" ry="1.5" fill="${dk}"/></g><circle cx="20" cy="20" r="11" fill="url(#${id}s)"/></g>`,
  moon: (c, id, dk) => `<clipPath id="${id}c"><circle cx="20" cy="20" r="10.5"/></clipPath><circle cx="20" cy="20" r="10.5" fill="url(#${id}p)"/><g clip-path="url(#${id}c)"><g class="c-craters"><circle cx="15.4" cy="16.4" r="2.7" fill="${dk}" opacity=".5"/><circle cx="23.8" cy="22.8" r="3.3" fill="${dk}" opacity=".5"/><circle cx="16.8" cy="25.4" r="1.7" fill="${dk}" opacity=".45"/><circle cx="25" cy="14.6" r="1.5" fill="${dk}" opacity=".45"/><circle cx="11.8" cy="21.6" r="1.2" fill="${dk}" opacity=".4"/><circle cx="31.4" cy="19" r="2" fill="${dk}" opacity=".45"/><circle cx="8" cy="15" r="1.6" fill="${dk}" opacity=".45"/><g transform="translate(-24 0)"><circle cx="15.4" cy="16.4" r="2.7" fill="${dk}" opacity=".5"/><circle cx="23.8" cy="22.8" r="3.3" fill="${dk}" opacity=".5"/><circle cx="16.8" cy="25.4" r="1.7" fill="${dk}" opacity=".45"/><circle cx="25" cy="14.6" r="1.5" fill="${dk}" opacity=".45"/><circle cx="11.8" cy="21.6" r="1.2" fill="${dk}" opacity=".4"/><circle cx="31.4" cy="19" r="2" fill="${dk}" opacity=".45"/><circle cx="8" cy="15" r="1.6" fill="${dk}" opacity=".45"/></g></g><circle cx="20" cy="20" r="10.5" fill="url(#${id}s)"/></g>`,
  pulsar: (c, id) => `<g class="c-glow"><circle cx="20" cy="20" r="10" fill="url(#${id}g)"/></g><g class="c-beams"><g transform="rotate(28 20 20)"><path d="M20 3.6 21.2 20 20 36.4 18.8 20z" fill="${c.hi}" opacity=".75"/></g></g><g class="c-spark"><path d="M20 11.4 21.5 18.5 28.6 20 21.5 21.5 20 28.6 18.5 21.5 11.4 20 18.5 18.5z" fill="${c.face}"/></g><circle cx="20" cy="20" r="2.9" fill="#fff"/>`,
  galaxy: (c, id) => `<ellipse cx="20" cy="20" rx="14" ry="9" transform="rotate(-18 20 20)" fill="url(#${id}g)" opacity=".3"/><g transform="translate(20 20) rotate(-18) scale(1 .72) translate(-20 -20)"><g class="c-arms"><path d="M32.2 24c-1 4.8-7 7.2-13 5.6M7.8 16c1-4.8 7-7.2 13-5.6" stroke="${c.from}" stroke-width="1.4" fill="none" stroke-linecap="round" opacity=".5"/><path d="M19.6 17C26 14.2 33.4 17.4 32.2 24 30.8 19.8 25.8 18.4 20.8 21.6z" fill="${c.from}"/><path d="M20.4 23C14 25.8 6.6 22.6 7.8 16 9.2 20.2 14.2 21.6 19.2 18.4z" fill="${c.from}"/><circle cx="29.6" cy="27.2" r=".9" fill="#fff"/><circle cx="10.4" cy="12.8" r=".9" fill="#fff"/><circle cx="25.6" cy="15.4" r=".7" fill="#fff" opacity=".85"/><circle cx="14.4" cy="24.6" r=".7" fill="#fff" opacity=".85"/></g></g><circle cx="20" cy="20" r="4.8" fill="url(#${id}g)"/><circle cx="20" cy="20" r="2" fill="#fff"/>`,
  comet: (c, id) => `<linearGradient id="${id}t" x1="25" y1="15" x2="6" y2="34" gradientUnits="userSpaceOnUse"><stop offset="0" stop-color="${c.from}" stop-opacity=".95"/><stop offset="1" stop-color="${c.to}" stop-opacity="0"/></linearGradient><g class="c-tail"><path d="M21.4 12.2 5.4 33.6 27.8 18.6z" fill="url(#${id}t)"/><path d="M22.8 11.6 9.4 24.6M27.6 16.8 14.8 30.4" stroke="${c.face}" stroke-opacity=".45" stroke-width=".8" stroke-linecap="round"/></g><circle cx="25" cy="15" r="7" fill="${c.hi}" opacity=".22"/><circle cx="25" cy="15" r="4.5" fill="${c.face}"/><circle cx="25" cy="15" r="4.5" fill="url(#${id}p)" opacity=".5"/>`,
  hole: (c, id) => `<linearGradient id="${id}d" x1="6" x2="34" gradientUnits="userSpaceOnUse"><stop offset="0" stop-color="${c.to}"/><stop offset=".45" stop-color="${c.face}"/><stop offset="1" stop-color="${c.to}"/></linearGradient><g class="c-disk"><g transform="rotate(-14 20 20)"><path d="M6.4 20a13.6 3.9 0 0 1 27.2 0" stroke="url(#${id}d)" stroke-width="2.2" fill="none" opacity=".7"/></g></g><path d="M11.6 18.6a8.6 8.6 0 0 1 16.8 0" stroke="${c.hi}" stroke-width="1.5" fill="none" opacity=".85" stroke-linecap="round"/><g class="c-ph"><circle cx="20" cy="20" r="7" fill="none" stroke="${c.hi}" stroke-width="1.2"/></g><circle cx="20" cy="20" r="6.3" fill="#000"/><g class="c-disk"><g transform="rotate(-14 20 20)"><path class="c-front" d="M6.4 20a13.6 3.9 0 0 0 27.2 0" stroke="url(#${id}d)" stroke-width="2.8" fill="none"/></g></g>`,
  rocket: (c, id, dk) => `<g transform="rotate(38 20 20)"><g class="c-rocket"><g class="c-flame"><path d="M17.5 27.2h5l-2.5 7.4z" fill="${WARN}"/><path d="M18.8 27.2h2.4l-1.2 4.2z" fill="#fff4d6"/></g><path d="M15.6 21.8l-3.8 4v3.6l3.8-1.8z" fill="${c.to}"/><path d="M24.4 21.8l3.8 4v3.6l-3.8-1.8z" fill="${c.to}"/><path d="M20 5.4c4 3.2 5.2 8.2 5.2 13.4v8.6h-10.4v-8.6c0-5.2 1.2-10.2 5.2-13.4z" fill="${c.face}"/><path d="M20 5.4c1.6 1.3 2.8 2.9 3.6 4.8h-7.2c.8-1.9 2-3.5 3.6-4.8z" fill="${c.to}"/><circle cx="20" cy="15.8" r="2.6" fill="${c.to}" stroke="${c.hi}" stroke-width="1"/><rect x="16.2" y="25.8" width="7.6" height="2" rx=".8" fill="${dk}"/></g></g>`,
  probe: (c) => `<g transform="rotate(-24 20 20)"><g class="c-pan"><rect x="3.6" y="17.4" width="10" height="5.2" rx=".6" fill="${c.to}" stroke="${c.hi}" stroke-width=".6"/><path d="M6.9 17.4v5.2M10.2 17.4v5.2" stroke="${c.hi}" stroke-width=".5" opacity=".8"/></g><path d="M13.6 20h2.8M23.6 20h2.8" stroke="${c.face}" stroke-width="1"/><g class="c-pan"><rect x="26.4" y="17.4" width="10" height="5.2" rx=".6" fill="${c.to}" stroke="${c.hi}" stroke-width=".6"/><path d="M29.7 17.4v5.2M33 17.4v5.2" stroke="${c.hi}" stroke-width=".5" opacity=".8"/></g><rect x="16.4" y="15.8" width="7.2" height="8.4" rx="1.5" fill="${c.face}"/><rect x="17.6" y="18" width="4.8" height="2.4" rx=".6" fill="${c.to}" opacity=".75"/><path d="M20 15.8v-3.2" stroke="${c.face}" stroke-width="1"/><circle cx="20" cy="12" r="1.3" fill="${c.hi}"/></g>`,
};
/** where each sky keeps its twinkling star, away from the body */
const C_STAR: Record<CosmosFace, number[]> = { saturn: [9.6, 9.8], giant: [31.4, 9.4], moon: [31.4, 9.4], pulsar: [9.6, 10.2], galaxy: [30.6, 31], comet: [10, 10], hole: [30.8, 9.4], rocket: [9.6, 10.2], probe: [30.4, 31] };
/** The inner markup of a celestial body. `small` — the drawing for 32 px and less: the background stars are gone and the
 *  body is larger, so that bodies stay told apart at 20 px. */
function svgC(ch: CosmosFace, c: Hue, id: string, small: boolean) {
  const dk = mix(c.to, D, .45), [sx, sy] = C_STAR[ch];
  const defs = `<defs><radialGradient id="${id}b" cx=".36" cy=".3" r=".85"><stop offset="0" stop-color="${mix(c.to, '#0b1020', .66)}"/><stop offset=".6" stop-color="${mix(c.to, '#080b16', .82)}"/><stop offset="1" stop-color="${mix(c.to, '#05070d', .9)}"/></radialGradient><clipPath id="${id}k"><circle cx="20" cy="20" r="19.5"/></clipPath><linearGradient id="${id}p" x1="0" y1="0" x2="1" y2="1"><stop offset="0" stop-color="${c.from}"/><stop offset="1" stop-color="${c.to}"/></linearGradient><radialGradient id="${id}s" cx=".32" cy=".3" r=".9"><stop offset=".45" stop-color="#000" stop-opacity="0"/><stop offset="1" stop-color="#000" stop-opacity=".5"/></radialGradient><radialGradient id="${id}g"><stop offset="0" stop-color="#fff" stop-opacity=".95"/><stop offset=".35" stop-color="${c.hi}" stop-opacity=".7"/><stop offset="1" stop-color="${c.hi}" stop-opacity="0"/></radialGradient></defs>`;
  const sky = `<circle cx="20" cy="20" r="19.5" fill="url(#${id}b)"/><circle cx="20" cy="20" r="19" fill="none" stroke="#fff" stroke-opacity=".12"/><g fill="#fff" opacity="${small ? 0 : .55}"><circle cx="9" cy="10.6" r=".6"/><circle cx="33" cy="26.4" r=".55"/><circle cx="7.6" cy="27.6" r=".45"/><circle cx="26.6" cy="34" r=".4"/><circle cx="15.4" cy="5.6" r=".4"/></g><path class="c-tw" d="M${sx} ${n(sy - 1.9)}l.5 1.4 1.4.5-1.4.5-.5 1.4-.5-1.4-1.4-.5 1.4-.5z" fill="#fff" opacity="${small ? 0 : .75}"/>`;
  const over = `<g class="c-passg"><circle cx="20" cy="4.6" r="1.2" fill="#fff"/></g>`;
  const body = small ? `<g transform="translate(20 20) scale(1.2) translate(-20 -20)">${C_BODY[ch](c, id, dk)}</g>` : C_BODY[ch](c, id, dk);
  // the body stays inside its sky: a comet or a rocket that flies off leaves through the edge
  return `${defs}<g class="k-root">${sky}<g clip-path="url(#${id}k)"><g class="k-body">${body}</g></g>${over}</g>`;
}

/* ---------- "Pixel": 12 × 12 sprites in three tones — o dark, b body, l light ---------- */
type Rows = Record<number, string>;
const SPRITES: Record<PixelFace, { base: string[]; eyes: Rows; lids: Rows; a1: Rows; a2: Rows }> = {
  pxrobot: { base: ['............', '............', '.....oo.....', '.oooooooooo.', '.ollbbbbbbo.', 'oobooooooboo', 'oobooooooboo', 'oobooooooboo', '.obbbbbbbbo.', '.obbllllbbo.', '.obbbbbbbbo.', '.oooooooooo.'],
    eyes: { 6: '....l..l....', 7: '....l..l....' }, lids: { 6: '....o..o....' }, a1: { 1: '.....ll.....' }, a2: { 1: '.....bb.....' } },
  pxowl: { base: ['............', 'oo........oo', 'oboooooooobo', 'obbbbbbbbbbo', 'oblllbblllbo', 'oblllbblllbo', 'oblllbblllbo', 'obbbbllbbbbo', 'obbblbblbbbo', '.obbbbbbbbo.', '..obbbbbbo..', '...oo..oo...'],
    eyes: { 5: '...o....o...' }, lids: { 4: '..bbb..bbb..', 5: '..bbb..bbb..' }, a1: { 0: 'o..........o' }, a2: { 0: '.o........o.' } },
  pxghost: { base: ['............', '....oooo....', '..oobbbboo..', '.obbbbbbbbo.', '.olbbbbbbbo.', 'oblllbblllbo', 'oblllbblllbo', 'obbbbbbbbbbo', 'obbbbbbbbbbo', 'obbbbbbbbbbo', 'obbbbbbbbbbo', '............'],
    eyes: { 5: '...o....o...', 6: '...o....o...' }, lids: { 5: '..bbb..bbb..' }, a1: { 11: 'ooo..oo..ooo' }, a2: { 11: '.oo.oooo.oo.' } },
  pxcat: { base: ['............', '.o........o.', '.oo......oo.', '.obo....obo.', '.obboooobbo.', '.olbbbbbbbo.', '.obbbbbbbbo.', '.obbbbbbbbo.', '.obbbllbbbo.', '.obbbbbbbbo.', '..obbbbbbo..', '...oooooo...'],
    eyes: { 6: '...o....o...', 7: '...o....o...' }, lids: { 6: '...b....b...' }, a1: { 8: 'o..........o' }, a2: { 7: 'o..........o' } },
  pxalien: { base: ['............', '............', '...oooooo...', '..olbbbbbo..', '.obbbbbbbbo.', 'obbbbbbbbbbo', 'obbbbbbbbbbo', 'obbbbbbbbbbo', '.obbbbbbbbo.', '..obbbbbbo..', '...obbbbo...', '....oooo....'],
    eyes: { 5: '..olo..olo..', 6: '...oo..oo...' }, lids: { 5: '..bbb..bbb..' }, a1: { 0: '..l......l..', 1: '...o....o...' }, a2: { 0: '.l........l.', 1: '..o......o..' } },
  pxpenguin: { base: ['............', '....oooo....', '...obbbbo...', '..obbbbbbo..', '..obllllbo..', '.obllllllbo.', '.oblloollbo.', '.obllllllbo.', '.obllllllbo.', '.obllllllbo.', '..obllllbo..', '..oo....oo..'],
    eyes: { 5: '....o..o....' }, lids: { 5: '....l..l....' }, a1: { 7: 'o..........o', 8: 'o..........o' }, a2: { 5: 'o..........o', 6: 'o..........o' } },
  pxknight: { base: ['............', '.....ll.....', '...oooooo...', '..obbbbbbo..', '.obllbbbbbo.', '.obbbbbbbbo.', '.oooooooooo.', '.obbboobbbo.', '.obbboobbbo.', '.obbbbbbbbo.', '..obbbbbbo..', '...oooooo...'],
    eyes: { 6: '...ll..ll...' }, lids: { 6: '...oo..oo...' }, a1: { 0: '......ll....' }, a2: { 0: '....ll......' } },
  pxbat: { base: ['............', '............', '...o....o...', '...oo..oo...', '...obbbbo...', 'ob.obbbbo.bo', 'obbobbbbobbo', 'obbbbbbbbbbo', 'obbbbbbbbbbo', 'o.oobbbboo.o', '....obbo....', '.....oo.....'],
    eyes: { 6: '....l..l....' }, lids: { 6: '....b..b....' }, a1: { 4: 'o..........o' }, a2: { 3: 'o..........o', 4: 'o..........o' } },
  pxbee: { base: ['............', '...o....o...', '....o..o....', '....oooo....', '...obbbbo...', '..obbbbbbo..', '..obbbbbbo..', '.oooooooooo.', '.ollllllllo.', '.oooooooooo.', '..obbbbbbo..', '....oooo....'],
    eyes: { 5: '....o..o....' }, lids: { 5: '....b..b....' }, a1: { 3: '.ll......ll.', 4: 'lll......lll' }, a2: { 4: '.ll......ll.', 5: 'll........ll' } },
};
function px(rows: Rows | undefined, tone?: Record<string, string>) {
  if (!rows) return '';
  const by: Record<string, string[]> = {};
  for (const [k, row] of Object.entries(rows)) {
    const y = +k;
    for (let x = 0; x < 12;) {
      const t = row[x];
      if (t === '.') { x++; continue; }
      let e = x; while (e < 12 && row[e] === t) e++;
      (by[t] ||= []).push(`M${x} ${y}h${e - x}v1h${x - e}z`);
      x = e;
    }
  }
  return Object.entries(by).map(([t, d]) => `<path d="${d.join('')}"${tone ? ` fill="${tone[t]}"` : ''}/>`).join('');
}
function svgD(ch: PixelFace, c: Hue) {
  const s = SPRITES[ch], tone = { o: mix(c.to, D, .7), b: c.to, l: c.from };
  const base = Object.fromEntries(s.base.map((r, i) => [i, r]));
  return `<g class="k-root"><g class="k-body"><g>${px(base, tone)}</g><g class="p-a1">${px(s.a1, tone)}</g><g class="p-a2">${px(s.a2, tone)}</g><g class="k-pup p-eyes">${px(s.eyes, tone)}<g class="p-lids">${px(s.lids, tone)}</g></g></g></g>`;
}

/* ---------- "Soft": the silhouette is the avatar ---------- */
function starPath(cx: number, cy: number, R: number, r: number) {
  let d = '';
  for (let i = 0; i < 10; i++) { const a = -Math.PI / 2 + i * Math.PI / 5, q = i % 2 ? r : R; d += (i ? 'L' : 'M') + n(cx + q * Math.cos(a)) + ' ' + n(cy + q * Math.sin(a)); }
  return d + 'Z';
}
const INK = '#11141c';
const E_SPEC: Record<SoftFace, { body: (f: string, c: Hue) => string; eyes: number[]; eyeGap?: number; hl: number[] | null; mouth: string }> = {
  star: { body: (f) => `<path d="${starPath(20, 21.6, 15, 7.6)}" fill="${f}" stroke="${f}" stroke-width="3.6" stroke-linejoin="round"/>`, eyes: [17.2, 22.4, 1.7, 2.25], hl: [15.2, 16.2, 1.1, 1.9, -30], mouth: `<path d="M18.7 26.4q1.3 1.1 2.6 0" stroke="${INK}" stroke-width="1.2" fill="none" stroke-linecap="round"/>` },
  bean: { body: (f) => `<path d="M12.8 8.4c4.6-3 11.4-2 14 2.8 1.4 2.6.4 4.8 1.4 7.2 1 2.4 3.8 3.8 3.8 7.8 0 5.8-5.6 9.4-12.2 9.4-6.4 0-11-4-11-11.2 0-6.6.4-12.6 4-16z" fill="${f}"/>`, eyes: [16.2, 21.6, 1.9, 2.5], eyeGap: 7.2, hl: [12.6, 14.2, 1.4, 2.6, 20], mouth: `<path d="M17.8 27q1.8 1.3 3.6 0" stroke="${INK}" stroke-width="1.3" fill="none" stroke-linecap="round"/>` },
  cloud: { body: (f) => `<g fill="${f}"><circle cx="13" cy="25.4" r="6.4"/><circle cx="20.8" cy="19" r="8.6"/><circle cx="28.4" cy="24.8" r="6.2"/><rect x="7.6" y="24" width="25.6" height="11" rx="5.5"/></g>`, eyes: [17, 26.2, 1.8, 2.3], eyeGap: 7, hl: [16.4, 14.6, 1.5, 2.3, -35], mouth: `<circle cx="14.2" cy="29.4" r="1.6" fill="#ff8fb1" opacity=".45"/><circle cx="26.8" cy="29.4" r="1.6" fill="#ff8fb1" opacity=".45"/><path d="M19.6 29.6q.9.8 1.8 0" stroke="${INK}" stroke-width="1.2" fill="none" stroke-linecap="round"/>` },
  flame: { body: (f) => `<path d="M20.4 4.2c.6 4.4 4.6 6.8 7.4 10.6 2.8 3.8 3.8 8.4 2.2 12.4-1.6 4.4-5.6 7.2-10 7.2s-8.4-2.8-10-7.2c-1.4-4-.6-8.4 2-11.6.6 2 1.8 3.4 3.4 4-.2-6 2.4-11.2 5-15.4z" fill="${f}"/>`, eyes: [16.9, 24.8, 1.8, 2.4], eyeGap: 6.4, hl: [24.4, 16.4, 1.2, 2.4, -25], mouth: `<path d="M18.5 29.4q1.5 1.2 3 0" stroke="${INK}" stroke-width="1.2" fill="none" stroke-linecap="round"/>` },
  drop: { body: (f) => `<path d="M20 3.8C25 10.6 31.6 16.9 31.6 24.6a11.6 11.6 0 0 1-23.2 0C8.4 16.9 15 10.6 20 3.8z" fill="${f}"/>`, eyes: [16.3, 25.2, 1.9, 2.5], eyeGap: 7.4, hl: [14.4, 18.6, 1.4, 2.8, 28], mouth: `<ellipse cx="20" cy="30" rx=".95" ry="1.05" fill="${INK}"/>` },
  sprout: { body: (f, c) => `<path d="M20 17.6c0-2.8.3-5 1.4-7.2" stroke="${c.to}" stroke-width="1.8" fill="none" stroke-linecap="round"/><g class="e-leaf"><path d="M21.3 10.6c.8-4 4.6-6.6 9.4-6-.9 4.4-4.9 6.8-9.4 6z" fill="${mix(c.from, c.to, .25)}"/><path d="M21 11.6c-1.8-2.8-4.8-3.8-7.6-2.8.9 3 4 4.3 7.6 2.8z" fill="${mix(c.from, c.to, .25)}"/></g><path d="M8.5 27.4a11.5 10.4 0 0 1 23 0v.4a7.2 7.2 0 0 1-7.2 7.2h-8.6a7.2 7.2 0 0 1-7.2-7.2z" fill="${f}"/>`, eyes: [16.4, 26.4, 1.8, 2.3], eyeGap: 7.2, hl: [13.6, 21.8, 1.3, 2.2, 40], mouth: `<path d="M18.5 30.2q1.5 1.1 3 0" stroke="${INK}" stroke-width="1.2" fill="none" stroke-linecap="round"/>` },
  shroom: { body: (f, c) => `<path d="M13.4 22.6h13.2v6.8a5.6 5.6 0 0 1-5.6 5.6h-2a5.6 5.6 0 0 1-5.6-5.6z" fill="${mix(c.face, c.from, .45)}" stroke="${mix(c.to, '#ffffff', .2)}" stroke-width=".9"/><g class="e-cap"><path d="M5.4 20.4C5.4 12.4 12 6.8 20 6.8s14.6 5.6 14.6 13.6c0 1.6-1.2 2.6-2.8 2.6H8.2c-1.6 0-2.8-1-2.8-2.6z" fill="${f}"/><g fill="#fff" opacity=".62"><circle cx="12.2" cy="14.4" r="1.9"/><circle cx="20.2" cy="10.8" r="1.6"/><circle cx="27.6" cy="15" r="2.1"/><circle cx="17" cy="18.2" r="1.2"/><circle cx="24.4" cy="19.6" r="1"/></g><g class="k-hat"></g></g>`, eyes: [17.6, 27.4, 1.45, 1.95], eyeGap: 4.8, hl: null, mouth: `<path d="M18.9 31q1.1.9 2.2 0" stroke="${INK}" stroke-width="1.1" fill="none" stroke-linecap="round"/>` },
  jelly: { body: (f, c) => `<g class="e-tent"><path d="M11.6 24.6q-1.7 2.6 0 5.2t0 5.2M17.2 24.6q1.7 2.4 0 4.8t0 4.4M22.8 24.6q-1.7 2.4 0 4.8t0 4.4M28.4 24.6q1.7 2.6 0 5.2t0 5.2" stroke="${c.to}" stroke-width="2.2" fill="none" stroke-linecap="round"/></g><path d="M7.6 22.6a12.4 12.4 0 0 1 24.8 0c0 1.4-1 2.3-2.4 2.3H10c-1.4 0-2.4-.9-2.4-2.3z" fill="${f}"/>`, eyes: [16, 18.2, 1.8, 2.3], eyeGap: 8, hl: [13.2, 14.8, 1.2, 2, 35], mouth: `<ellipse cx="20" cy="21.8" rx=".85" ry=".95" fill="${INK}"/>` },
  parcel: { body: (f, c) => `<rect x="7" y="10.6" width="26" height="24.4" rx="8" fill="${f}"/><rect x="18.2" y="10.6" width="3.6" height="24.4" fill="${mix(c.face, c.from, .35)}" opacity=".85"/><g class="e-bow"><path d="M20 10.8c-2.4-3.8-7-3.8-7-1 0 2.4 4.4 1.8 7 1zM20 10.8c2.4-3.8 7-3.8 7-1 0 2.4-4.4 1.8-7 1z" fill="${mix(c.face, c.from, .35)}" stroke="${c.to}" stroke-width=".9" stroke-linejoin="round"/></g>`, eyes: [14.4, 22.4, 1.8, 2.35], eyeGap: 11.2, hl: [11, 15.2, 1.2, 2, 0], mouth: `<path d="M18.4 27.8q1.6 1.2 3.2 0" stroke="${INK}" stroke-width="1.2" fill="none" stroke-linecap="round"/>` },
};
function svgE(ch: SoftFace, c: Hue, id: string) {
  const s = E_SPEC[ch], f = `url(#${id})`, mid = mix(c.from, c.to, .3);
  const [ex, ey, rx, ry] = s.eyes, gap = s.eyeGap ?? 5.6, ex2 = n(ex + gap);
  const eyes = `<g class="k-eyes"><g class="k-pup"><ellipse cx="${ex}" cy="${ey}" rx="${rx}" ry="${ry}" fill="${INK}"/><ellipse cx="${ex2}" cy="${ey}" rx="${rx}" ry="${ry}" fill="${INK}"/><circle cx="${n(ex + rx * .38)}" cy="${n(ey - ry * .4)}" r="${n(rx * .36)}" fill="#fff"/><circle cx="${n(ex2 + rx * .38)}" cy="${n(ey - ry * .4)}" r="${n(rx * .36)}" fill="#fff"/></g></g>`;
  const hl = s.hl ? `<ellipse cx="${s.hl[0]}" cy="${s.hl[1]}" rx="${s.hl[2]}" ry="${s.hl[3]}" transform="rotate(${s.hl[4]} ${s.hl[0]} ${s.hl[1]})" fill="#fff" opacity=".42"/>` : '';
  return `<defs><linearGradient id="${id}" x1="0" y1="6" x2="0" y2="36" gradientUnits="userSpaceOnUse"><stop offset="0" stop-color="${mid}"/><stop offset="1" stop-color="${c.to}"/></linearGradient></defs><g class="k-root"><g class="k-body">${s.body(f, c)}${hl}${s.mouth || ''}${eyes}<g class="k-acc"></g></g></g><path class="e-spark" d="M32 2.6l1 2.8 2.8 1-2.8 1-1 2.8-1-2.8-2.8-1 2.8-1z" fill="#fff6c2"/>`;
}

/** The head of each soft creature for an accessory (faces/dress.ts HeadAnchor): the top a hat sits on, the line of its
 *  eyes. A flame's tip and a sprout's leaf take no hat, a star's point no headphones; a parcel has its own bow. A
 *  mushroom's hat rides its cap. */
export const SOFT_ANCHOR: Record<SoftFace, HeadAnchor> = {
  star: { hx: 20, hy: 7.4, hw: 9, ey: 22.4, ex: 2.8, no: ['headphones'] },
  bean: { hx: 19.8, hy: 6.6, hw: 13, ey: 21.6, ex: 3.6 },
  cloud: { hx: 20.5, hy: 10.8, hw: 13, ey: 26.2, ex: 3.5 },
  flame: { hx: 20.1, hy: 4.6, hw: 8, ey: 24.8, ex: 3.2, no: ['headphones', 'cap', 'tophat', 'crown', 'bow'] },
  drop: { hx: 20, hy: 5.2, hw: 8, ey: 25.2, ex: 3.7 },
  sprout: { hx: 20, hy: 17.2, hw: 15, ey: 26.4, ex: 3.6, no: ['headphones', 'cap', 'tophat', 'crown', 'halo'] },
  shroom: { hx: 20, hy: 7.2, hw: 18, ey: 27.4, ex: 2.4 },
  jelly: { hx: 20, hy: 10.6, hw: 15, ey: 18.2, ex: 4 },
  parcel: { hx: 20, hy: 10.6, hw: 20, ey: 22.4, ex: 5.6, no: ['bow'] },
};

/** What a set's characters may wear: a backdrop behind a bare silhouette, an accessory on the heads of the table (faces/
 *  dress.ts). One line a set; a set that is not here wears nothing (a tile and a celestial body have their backdrop). */
const DRESS: Partial<Record<FaceSet, { backdrop?: boolean; anchors?: Readonly<Record<string, HeadAnchor>> }>> = {
  soft: { backdrop: true, anchors: SOFT_ANCHOR },
  pixel: { backdrop: true },
  blok: { backdrop: true },
  beast: { backdrop: true, anchors: BEAST_ANCHOR },
};
/** The backdrops the form offers a character (`none` first), nothing when it takes none */
export const backdropsFor = (face: Face): readonly Backdrop[] => (DRESS[setOf(face)]?.backdrop ? BACKDROPS : []);
/** The accessories the form offers a character (`none` first), nothing when it has no head */
export function accessoriesFor(face: Face): readonly Accessory[] {
  const a = DRESS[setOf(face)]?.anchors?.[face];
  return a ? ACCESSORIES.filter((x) => !a.no?.includes(x)) : [];
}

/** The characters whose own trick has words (i18n/messages/beasts.ts `bots.trick.*`): the animals, and the tiles, whose own
 *  move got a move of the whole face */
const TRICK_WORDS = new Set<string>([...SETS.beast, ...SETS.tile]);
/** The words of a character's own trick where it has them — "wags its tail" —, else null */
export const faceTrick = (face: Face): string | null => (TRICK_WORDS.has(face) ? t(`bots.trick.${face}`) : null);
/** The hint of a character in the gallery and the name a screen reader reads of its button (BotAvatarField.svelte): its name, and what
 *  its own trick is where it has words — "fox cub — wags its tail" */
export const faceHint = (face: Face) => { const trick = faceTrick(face); return trick ? t('bots.faceTrick', { name: t(`bots.face.${face}`), trick }) : t(`bots.face.${face}`); };

/** A drawn avatar: the character, its colour, what stands behind it and what it wears (`none` — nothing) */
export type FaceAvatar = { kind: 'face'; face: Face; color: Color; backdrop: Backdrop; accessory: Accessory };
export type Avatar = FaceAvatar | { kind: 'image'; hash: string } | null;
/** The avatar as the record carries it: `face:<face>:<color>[:<backdrop>[:<accessory>]]` (a skipped place `none`, the
 *  trailing `none`s left out) or `image:<hash>`. A character or a colour the app does not know draws the neutral
 *  placeholder; a backdrop or an accessory it does not know is left out. */
export function parseAvatar(v: string | null | undefined): Avatar {
  const s = (v ?? '').trim();
  const f = s.match(/^face:([a-z]+):([a-z]+)(?::([a-z]+))?(?::([a-z]+))?$/);
  if (f && SET_OF.has(f[1]) && (COLORS as readonly string[]).includes(f[2])) {
    const backdrop = (BACKDROPS as readonly string[]).includes(f[3]) ? (f[3] as Backdrop) : 'none';
    const accessory = (ACCESSORIES as readonly string[]).includes(f[4]) ? (f[4] as Accessory) : 'none';
    return { kind: 'face', face: f[1] as Face, color: f[2] as Color, backdrop, accessory };
  }
  const i = s.match(/^image:([0-9a-f]{16,64})$/);
  if (i) return { kind: 'image', hash: i[1] };
  return null;
}
/** The record of a drawn avatar, in its one spelling: what is `none` at the end is left out, so a bare character stays
 *  `face:<face>:<color>` */
export const faceAvatar = (face: Face, color: Color, backdrop: Backdrop = 'none', accessory: Accessory = 'none') =>
  `face:${face}:${color}${accessory !== 'none' ? `:${backdrop}:${accessory}` : backdrop !== 'none' ? `:${backdrop}` : ''}`;
/** The box a character is drawn in: a sprite is 12 × 12, the rest 40 × 40. */
export const faceBox = (face: Face) => (setOf(face) === 'pixel' ? '0 0 12 12' : '0 0 40 40');
/** The inner markup of a drawn avatar (the `<svg>` around it has the box of `faceBox`); `gid` — an id unique to the
 *  drawing (several avatars are on one page), its gradients and clips are named by it; `small` — the avatar is 32 px or
 *  less (a celestial body is then drawn larger, without the stars of its sky). A tile is the face (`fa-body`) over the
 *  coloured square — what an owl tilts and a ghost lifts — and `k-root` around both, which a somersault turns. */
export function faceMarkup(face: Face, color: Color, gid: string, small = false): string {
  const c = PALETTE[color];
  switch (setOf(face)) {
    case 'cosmos': return svgC(face as CosmosFace, c, gid, small);
    case 'pixel': return svgD(face as PixelFace, c);
    case 'soft': return svgE(face as SoftFace, c, gid);
    case 'sea': return svgSea(face, c, gid, small);
    case 'sign': return svgSign(face, c, gid, small);
    case 'blok': return svgBlok(face, c, gid, small);
    case 'beast': return svgBeast(face, c, gid);
    default: return `<defs><linearGradient id="${gid}" x1="0" y1="0" x2="1" y2="1"><stop offset="0" stop-color="${c.from}"/><stop offset="1" stop-color="${c.to}"/></linearGradient></defs><g class="k-root"><rect width="40" height="40" rx="11" fill="url(#${gid})"/><g class="fa-body">${FACE_SVG[face as TileFace](c.face, c.hi)}</g></g>`;
  }
}
/** What a drawn avatar wears of what its record says: what fits its character (a hat on a flame, a backdrop behind a tile
 *  are left out) */
export function worn(a: FaceAvatar): { backdrop: Backdrop; accessory: Accessory } {
  const d = DRESS[setOf(a.face)], anchor = d?.anchors?.[a.face];
  return { backdrop: d?.backdrop ? a.backdrop : 'none', accessory: anchor && !anchor.no?.includes(a.accessory) ? a.accessory : 'none' };
}
/** The inner markup of a drawn avatar with what it wears (`worn`): the character (`faceMarkup`) on its backdrop, with its
 *  accessory. `small` — as `faceMarkup`'s; `tiny` — 20 px and less, where an accessory of thin lines is left out. */
export function avatarMarkup(a: FaceAvatar, gid: string, small = false, tiny = false): string {
  const svg = faceMarkup(a.face, a.color, gid, small);
  const { backdrop, accessory } = worn(a);
  if (backdrop === 'none' && accessory === 'none') return svg;
  const set = setOf(a.face);
  return dress(svg, { box: set === 'pixel' ? 12 : 40, backdrop, accessory, anchor: DRESS[set]?.anchors?.[a.face], c: PALETTE[a.color], small, tiny });
}
/** Ready roles: the label kept in the record, the personality text it fills in. `custom` — the owner's own words. */
export const ROLES = ['coordinator', 'reviewer', 'tester', 'custom'] as const;
export type Role = (typeof ROLES)[number];
export const roleLabel = (r: string) => ((ROLES as readonly string[]).includes(r) ? t(`bots.role.${r}`) : r || t('bots.role.custom'));
export const roleSoul = (r: string) => (r === 'coordinator' || r === 'reviewer' || r === 'tester' ? t(`bots.soul.${r}`) : '');

/** Which field of the form a refusal of the service is about. The service answers in sentences (agents/src/bots.rs):
 *  a taken name and a stopped workspace are 409, the rest 400; the words of the sentence tell the field. `engine` — the
 *  block "Bot engine": the engine, the model of the chat, the sign-in; `mode` stands in the same block; `threads` — "at a
 *  time", how many of the bot's conversations are in a turn at once; `workerEngines` — the engines of its workers. */
export type BotField = 'workspace' | 'name' | 'avatar' | 'role' | 'engine' | 'mode' | 'threads' | 'workers' | 'workerEngines' | 'budget' | 'advanced' | 'soul' | 'form' | 'requests' | 'jobs';
/** The block of the form a field of the record stands in (a refusal names the field) */
// (a refusal may name any field of the record the service checks: those the form has no place of their own for stand where they
// belong — the name the slug is made from, the workers' model and effort by the workers, the time of rest among the rest; the
// memory's and the access's settings, named through a dot, in the form's own place of its refusals)
const FIELD_OF: Record<string, BotField> = { workspace: 'workspace', name: 'name', slug: 'name', avatar: 'avatar', role: 'role', soul: 'soul', agent: 'engine', model: 'engine', account: 'engine', mode: 'mode', max_threads: 'threads', max_workers: 'workers', worker_mode: 'workers', worker_model: 'workers', worker_effort: 'workers', worker_engines: 'workerEngines', budget_task_usd: 'budget', budget_thread_usd: 'budget', budget_day_usd: 'budget', effort: 'advanced', place: 'advanced', idle_stop_secs: 'advanced', memory: 'form', access: 'form',
  // the switches of the bot's requests (`requests_allowed`, `requests_allowed.<switch>` — the form says which, botRequests.ts)
  requests_allowed: 'requests',
  // the jobs a new bot is made with, its template (the field stands where the role stood)
  jobs: 'jobs', template: 'role' };
export function errorField(e: unknown): BotField {
  // a refusal that names its field stands at it; one that does not (an older service) — by its words
  const named = (e as { field?: unknown } | null)?.field;
  const key = typeof named === 'string' ? named.split('.')[0] : '';
  if (key && Object.prototype.hasOwnProperty.call(FIELD_OF, key)) return FIELD_OF[key];
  const m = told(e).toLowerCase();
  const status = (e as { status?: number } | null)?.status ?? 0;
  for (const [r, field] of BOT_WORDS) if (r.test(m)) return field as BotField;
  if (status === 413) return 'avatar';
  if (status === 409) return 'name';
  return 'form';
}

// ---- the bot's engine
/** `account` of a bot whose chat goes through the project's gate with no account (the service's `GATE`); an empty one is
 *  the pool — the core's own choice, as for an ordinary conversation. */
export const GATE_ACCOUNT = 'gate';
export type SignIn = 'gate' | 'account' | 'pool';
export const signInOf = (account: string): SignIn => (account === GATE_ACCOUNT ? 'gate' : account ? 'account' : 'pool');
/** The engines that read a sign-in of each provider; a provider not here — the gate, another proxy, a router's key —
 *  carries every engine. The core's rule (cloudd failover.rs `account_fits`), which the service checks a save by. */
const OWN_SIGN_INS: [string, string[]][] = [['claude', ['claude', 'anthropic']], ['codex', ['codex', 'openai']], ['antigravity', ['antigravity', 'gemini', 'google']], ['dsh', ['deepseek']]];
export function accountFits(engine: string, provider: string): boolean {
  const own = OWN_SIGN_INS.find(([, ps]) => ps.includes(provider));
  return !own || own[0] === (engine || 'claude');
}
/** The engines of the workspace a bot can run on: installed, with `bot` in the catalog. An older adapter sends no `bot`
 *  at all — Claude Code only, as then. `keep` — the bot's own engine, listed whatever the catalog says (a catalog not
 *  read yet, an engine taken out since). */
export function botEngines(list: Engine[], keep: string | null | undefined, titleOf: (id: string) => string): { id: string; title: string }[] {
  const old = list.length > 0 && list.every(e => e.bot === undefined);
  const out = list.filter(e => e.installed && (old ? e.id === 'claude' : !!e.bot)).map(e => ({ id: e.id, title: e.title }));
  if (keep && !out.some(e => e.id === keep)) out.unshift({ id: keep, title: list.find(e => e.id === keep)?.title ?? titleOf(keep) });
  return out;
}
/** The bot's modes on an engine: the catalog's; without it (not read, an older adapter) — what is known: Claude Code has both,
 *  any other engine only hands (agentd bots.rs `engine_bot`). */
export function botModes(e: Engine | null | undefined, id: string): ('dispatcher' | 'full')[] {
  if (e?.bot?.modes?.length) return e.bot.modes.filter(m => m === 'dispatcher' || m === 'full');
  return id === 'claude' ? ['dispatcher', 'full'] : ['full'];
}

/** A call of the bot's own tools (`mcp__bot__<name>`, the MCP server `bot` of agentd). */
export const BOT_TOOL = 'mcp__bot__';
export const botTool = (name?: string | null) => (name && name.startsWith(BOT_TOOL) ? name.slice(BOT_TOOL.length) : null);
/** The JSON text a bot tool answered with; null when it is not JSON (an error sentence). */
export function toolJson(text: string | undefined | null): Record<string, any> | null {
  if (!text) return null;
  try { const v = JSON.parse(text); return v && typeof v === 'object' ? v : null; } catch { return null; }
}

/** A message a bot wrote into a conversation it did not start: the user event carries `from_bot` and its text starts with
 *  the line `Message from the bot "<name>":` and an empty line — for the engine, which reads the text. The feed shows the
 *  bot's portrait and name instead, so that line is taken off; a text without it stays as it is. */
export const FROM_BOT_HEAD = /^Message from the bot "[^\n]*":[ \t]*(?:\r?\n|$)(?:[ \t]*\r?\n)?/;
export const withoutBotHead = (text: string) => text.replace(FROM_BOT_HEAD, '');

/** The fenced message agentd sends the bot about a worker: what the worker summed up, without the fence and the header
 *  lines. Any other text is given back as it is. */
export function eventSummary(text: string): string {
  const s = text.replace(/\r/g, '');
  // `result:` — the label agentd writes; the Russian word for it ("itog:") — what an early build wrote
  const at = s.search(RESULT_HEAD);
  if (at < 0) return s.replace(/^<<<[^\n]*\n?/, '').replace(/\n?>>>\s*$/, '').trim();
  return s.slice(at).replace(RESULT_HEAD, '').replace(/\n?>>>\s*$/, '').trim();
}
/** What a bot has read at its turn in a room of the bots (agents roomtext.rs): the text as it is, without the lines of the fence alone. `eventSummary` does not do
 *  for it: the owner's words stand behind the fence, whole, and a line "result:" of his is no label of the adapter */
export const roomRead = (text: string): string => text.replace(/\r/g, '').replace(/^<<<[^\n]*\n(?:event: room\n)?/, '').replace(/(^|\n)>>>(?=\n|$)/, '$1').trim();
/** A fenced text whose lines the adapter indents (so that nothing in it reads as a heading of the fence): the common
 *  indent taken off, for reading; a text without one is given back as it is */
export function dedent(text: string): string {
  const lines = text.split('\n');
  const pads = lines.filter(l => l.trim()).map(l => /^[ \t]*/.exec(l)![0].length);
  const cut = pads.length ? Math.min(...pads) : 0;
  return cut ? lines.map(l => l.slice(Math.min(cut, /^[ \t]*/.exec(l)![0].length))).join('\n') : text;
}
