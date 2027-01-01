// The views of a bot in its section. One row under the bot's head names them — "Chat · Files · Work N · Memory · Settings" —; a
// pinned one stands as a panel beside the conversation while the width allows it (and then has no tab), else it stays a tab. The
// order of the row is the order the panels stand in. Here only what is counted: what stands, how wide; the places are Bots.svelte's.
import type { Snippet } from 'svelte';
import type { Span } from './fold.svelte';

export type BotView = 'chat' | 'files' | 'work' | 'memory' | 'settings';
/** a view that may stand beside the conversation: any but the chat */
export type BotPane = Exclude<BotView, 'chat'>;
export const BOT_VIEWS: readonly BotView[] = ['chat', 'files', 'work', 'memory', 'settings'];
export const BOT_PANES: readonly BotPane[] = ['files', 'work', 'memory', 'settings'];
/** How a panel shares the width with the conversation (`.pane.main { flex: 1 1 620px }`, `.pane.aux { flex: calc(grow × 1000) 1 basis;
 *  max-width: max }`): it takes the spare width first, up to `max`, then the conversation does; below the sum of the bases both give
 *  way together. */
export const PANE: Record<BotPane, { basis: number; grow: number; max: number }> = {
  files: { basis: 400, grow: 1, max: 520 },
  work: { basis: 360, grow: 1, max: 520 },
  memory: { basis: 400, grow: 1, max: 560 },
  settings: { basis: 460, grow: 1, max: 640 },
};
/** what stands from the start: "Work", then "The bot’s memory" — on a laptop only the first fits */
export const PINNED_DEFAULT: readonly BotPane[] = ['work', 'memory'];
/** "wider" and "narrower" of a panel: a step, its least width, what it leaves the conversation at most (the inspector's step —
 *  state.svelte.ts `sideStep`) */
export const PANE_STEP = 180, PANE_MIN = 300, CONV_MIN = 400;
/** The conversation's share in the rule: the first panel may squeeze it to 520 px and itself to 82 % of its basis; every next one
 *  needs the conversation's 620 px and the full bases of those standing */
const FIRST_CONV = 520, FIRST_SHARE = 0.82, NEXT_CONV = 620;
/** A low screen (a window lower than 520 px — `viewport.side`, viewport.svelte.ts; not the taller low screen, whose conversation stays
 *  in height) lays the conversation out in width — the feed the whole height, the composer a column beside it — only from a block 540
 *  px wide. There no panel squeezes the conversation below its basis, the first one either (its block is then 572–588 px beside the
 *  main area's paddings), and a width the owner gave a panel leaves it as much: squeezed to 520 px the block was 488 px, not laid out
 *  in width, and the feed some 100 px of a window of 480 */
export const LOW_CONV = 620;
/** Where no panel stands at all, whatever is pinned: a window narrower than 900 px (the app's phone layout, to 599 px, among them), and
 *  a window a fold or a hinge divides — that one is asked of fold.svelte.ts (`noPanesNow`), the one source of a fold: a screen whose
 *  segments make a page too small to be one is a screen without a fold and keeps its panels. Not a low window under a finger: an
 *  Android tablet's keyboard makes the window that low (index.html: interactive-widget=resizes-content), and the panel the owner types
 *  in must not go; a phone on its side has none by its width — its main area is narrower than the first panel needs */
export const NO_PANES = '(max-width: 899px)';
export const noPanesNow = (span: Span) => !!span || (typeof matchMedia === 'function' && matchMedia(NO_PANES).matches);
/** Whether a panel may stand at all in a main area `avail` px wide: the narrowest of the views fits as the first panel ("Work": 520 +
 *  360 × 0.82 = 815.2 px; on a low screen 620 + 360 = 980 px). Where none may, the head has no menu of the panels */
export const panesMay = (views: readonly BotView[], avail: number, low = false) => views.some(v => v !== 'chat' && (low ? LOW_CONV + PANE[v].basis : FIRST_CONV + PANE[v].basis * FIRST_SHARE) <= avail);

export const isPane = (v: unknown): v is BotPane => typeof v === 'string' && (BOT_PANES as readonly string[]).includes(v);
/** the icon of a view: the conversation's own as SessionPane draws them, the bot's as its menu "⋯" has them */
export const VIEW_ICON: Record<BotView, string> = { chat: 'chat', files: 'folder', work: 'task', memory: 'book', settings: 'settings' };

/** A tab of the row of views (ViewTabs.svelte): its key, its words and icon; a number after the words (the bot's workers; the chat's
 *  messages come while a view covered it — `news`: drawn as new): seen without the words too; the chat waits for the owner's decision —
 *  a mark in the warning's colour in the place of the number; the name a screen reader hears and the hint says, the number in words
 *  ("Work, workers: 2", "Chat, new: 2", "Chat, waits for your decision"); a line before it (the bot's views after a worker's own) */
export type ViewTab = { key: string; label: string; icon: string; n?: number; news?: boolean; waits?: boolean; name?: string; sep?: boolean; unsaved?: boolean };
/** What the section of bots puts into the pane of a bot's conversation (SessionPane.svelte): the bot's views after the pane's own tabs,
 *  the one selected (null — one of the pane's own), how one is picked (null — the pane's own), the row's name, what a view shows, what
 *  stands over the conversation under the row (the lines of an opening, a refusal, a stopped workspace), the buttons of a view at the
 *  row's end */
export type PaneViews = { items: ViewTab[]; sel: string | null; pick: (key: string | null) => void; label: string; body: Snippet; lead?: Snippet; tools?: Snippet };

/** The panels that stand beside the conversation: the pinned views among `views`, in its order, while they fit `avail` — the width of
 *  the section's main area without the list of bots. A view that does not fit does not stop the next ones; the sums count the bases,
 *  not the widths the owner gave. `low` — a low screen: the first panel too leaves the conversation its basis (`LOW_CONV`). */
export function dockedFor(views: readonly BotView[], pinned: readonly BotPane[], avail: number, low = false): BotPane[] {
  const out: BotPane[] = []; let sum = 0;
  for (const v of views) {
    if (v === 'chat' || !pinned.includes(v)) continue;
    const b = PANE[v].basis; const need = out.length ? NEXT_CONV + sum + b : low ? LOW_CONV + b : FIRST_CONV + b * FIRST_SHARE;
    if (need <= avail) { out.push(v); sum += b; }
  }
  return out;
}

/** How wide the panel `v` may be among `docked`: not wider than 60 % of the section with its list (`stage`), nor than what leaves the
 *  conversation 400 px beside the other panels — their given width or their basis; on a low screen (`low`) 620 px, `LOW_CONV` */
export function paneRoom(v: BotPane, docked: readonly BotPane[], widths: Partial<Record<BotPane, number>>, avail: number, stage: number, low = false): number {
  const others = docked.filter(x => x !== v).reduce((s, x) => s + (widths[x] || PANE[x].basis), 0);
  return Math.min(Math.floor(stage * 0.6), Math.floor(avail - (low ? LOW_CONV : CONV_MIN) - others));
}

/** The width the owner gave the panel, as far as the room lets it now; 0 — the layout decides (none given, or less than 300 px of room:
 *  the given width waits and comes back with the room) */
export function paneWidth(v: BotPane, docked: readonly BotPane[], widths: Partial<Record<BotPane, number>>, avail: number, stage: number, low = false): number {
  const w = widths[v]; if (!w) return 0;
  const room = paneRoom(v, docked, widths, avail, stage, low);
  return room >= PANE_MIN ? Math.max(PANE_MIN, Math.min(w, room)) : 0;
}
