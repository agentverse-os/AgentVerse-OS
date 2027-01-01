// The notifications of this device whose thing is over (agents/src/notesover.rs): a request the owner has answered on another one, "answer ready" of a chat he has
// read there. A window of the app that is open closes them itself — by the word of the hub, and all that are over when the app opens or comes back —, so nothing
// has to be sent here to close them. Each has its number: a later one under the same tag stays. What was closed is told to the service. The worker does the same
// with a push (public/sw-extra.js), and says that it can: the service sends one made for that alone to no other.
import { own } from './api';
import { deviceId } from './device';
import { data, hubTaps } from './state.svelte';

type Over = [tag: string, note: number | null];
const overOf = (v: unknown): Over[] => (Array.isArray(v) ? v.filter((x): x is unknown[] => Array.isArray(x) && typeof x[0] === 'string').map((x) => [x[0] as string, typeof x[1] === 'number' ? x[1] : null]) : []);
const worker = async (): Promise<ServiceWorkerRegistration | null> => { try { return (await navigator.serviceWorker?.getRegistration()) ?? null; } catch { return null; } };
async function tell(body: Record<string, unknown>): Promise<Over[]> {
  const sub = await (await worker())?.pushManager?.getSubscription().catch(() => null);
  try { return overOf((await own<{ over?: unknown }>('POST', '/push/notes', { ...(sub ? { endpoint: sub.endpoint } : {}), ...body }))?.over); } catch { return []; }
}
async function close(over: Over[]): Promise<Over[]> {
  const gone: Over[] = [], reg = over.length ? await worker() : null; if (!reg?.getNotifications) return gone;
  for (const n of await reg.getNotifications()) {
    const note = typeof n.data?.note === 'number' ? n.data.note : null, o = over.find((x) => x[0] === n.tag); if (!o || (o[1] !== null && note !== null && note > o[1])) continue;
    n.close(); gone.push([n.tag, note]);
  }
  return gone;
}

let last = 0, busy = false, able = false;
/** Everything of ours that stands on the device is gone through; `can` — its worker knows how to close */
export async function sweepNotes(can = false): Promise<void> {
  // (its word that it can comes as the first look is under way)
  if (busy) { able ||= can; return; }
  if (data.knows('read_marks') !== true || (!can && last && performance.now() - last < 2000)) return; busy = true; last = performance.now();
  try {
    const shown = ((await (await worker())?.getNotifications?.()) ?? []).filter((n) => n.tag && n.data?.kind).map((n) => { const { kind, note, project, id, request_id, room, flow, run, step, asked, other } = n.data; return { tag: n.tag, kind, note, project, id, request_id, room, flow, run, step, asked, other }; });
    const gone = await close(await tell({ shown, ...(can ? { closes: true } : {}) })); if (gone.length) void tell({ gone });
  } finally { busy = false; if (able) { able = false; void sweepNotes(true); } }
}
/** The app is open: called once (App.svelte); what it gives back ends it */
export function watchNotes(): () => void {
  const sw = navigator.serviceWorker; if (!sw) return () => {};
  // (the worker that is there is asked: one of before says nothing. The number of this browser goes to it, for the answers it gives from a notification)
  const ask = async () => { (await worker())?.active?.postMessage({ kind: 'can', device: deviceId() }); };
  const said = (e: MessageEvent) => { if (e.data?.kind === 'can' && e.data.closes === true) void sweepNotes(true); };
  const heard = (m: Record<string, unknown>) => { if (m.kind === 'notes_over') void close(overOf(m.over)).then((gone) => { if (gone.length) void tell({ gone }); }); else if (m.kind === 'hub_open') void sweepNotes(); };
  const seen = () => { if (document.visibilityState === 'visible') void sweepNotes(); };
  sw.addEventListener('message', said); sw.addEventListener('controllerchange', ask); window.addEventListener('agents:push', ask); hubTaps.add(heard); document.addEventListener('visibilitychange', seen); void ask(); void sweepNotes();
  return () => { sw.removeEventListener('message', said); sw.removeEventListener('controllerchange', ask); window.removeEventListener('agents:push', ask); hubTaps.delete(heard); document.removeEventListener('visibilitychange', seen); };
}
