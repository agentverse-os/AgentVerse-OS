// The questions of a room (RoomAsk.svelte), for all three parts of the second step: asked from wherever the press was — the panel, the page of a schedule, a
// message that does not go —, one at a time. Like the windows of the app it is mounted into the root of the page, not where it was asked (modelPicker.svelte.ts).
// A finger that presses twice does not answer it with the second press, nor reach what lies behind it with the one that closes it: "Delete the room" would be done
// by a slip.
import { mount, unmount } from 'svelte';
import { HURRY } from '../fileLook';
import RoomAsk, { type Ask } from './RoomAsk.svelte';
export type { Ask, Lines } from './RoomAsk.svelte';

/** Nothing under the finger takes a press for a moment: a question has just come under it, or has gone from there */
function still(): void { const el = document.createElement('div'); el.dataset.still = ''; Object.assign(el.style, { position: 'fixed', inset: '0', zIndex: '1000' }); (document.getElementById('app') ?? document.body).append(el); setTimeout(() => el.remove(), HURRY); }

let shut: (() => void) | null = null;
/** the browser stands at the entry of a question */
const asked = (): boolean => (history.state as { roomAsk?: unknown } | null)?.roomAsk === true;
/** …and leaves it; over when it has: what comes of the answer may move in the history too, and two steps at a time would be one */
const leave = (): Promise<void> => new Promise((ok) => { if (!asked()) return ok(); const c = setTimeout(over, 500); function over() { clearTimeout(c); window.removeEventListener('popstate', over); ok(); } window.addEventListener('popstate', over); history.back(); });
/** true — he has pressed the second button and it was done; false — he has thought better of it, or the question was taken away before */
export function askRoom(ask: Ask): Promise<boolean> {
  shut?.(); still(); const host = (document.getElementById('app') ?? document.body).appendChild(document.createElement('div'));
  return new Promise((ok) => {
    // (taken away while it is being done — the room he deletes goes, and its question with it —: what came of it is said all the same)
    let doing: Promise<string> | null = null; const go = (): Promise<string> => { const p = (doing = (async () => ask.go())()); p.then((no) => { if (no) doing = null; }, () => { doing = null; }); return p; };
    // (`hand` — he has closed it; taken away with its room, or by another question, it leaves nothing for a second press)
    const end = (done: boolean, hand = true) => { if (shut !== mine) return; shut = null; window.removeEventListener('popstate', back); void unmount(view); host.remove(); if (hand) still(); const left = leave(), say = (x: boolean) => void left.then(() => ok(x)); if (done || !doing) say(done); else doing.then((no) => say(!no), () => say(false)); }, mine = () => end(false, false);
    // (an entry of its own in the browser's history: Back of the phone is "Cancel", and what lies under the question — the panel, a page of the schedule — stays)
    const back = () => { if (!asked()) end(false); }; history.pushState({ ...((history.state as Record<string, unknown> | null) ?? {}), roomAsk: true }, ''); window.addEventListener('popstate', back);
    shut = mine; const view = mount(RoomAsk, { target: host, props: { ask: { ...ask, go }, onclose: end } });
  });
}
/** The room it was asked of is not on the screen any more */
export const dropAsk = (): void => shut?.();
