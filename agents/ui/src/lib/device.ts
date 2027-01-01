// This browser among the owner's devices: a number it has made up for itself, kept by it alone. An answer to a request goes with it, so the feed can say "Allowed
// on another device" — on every device but the one that has answered. It says nothing of the device, and stays when the owner signs out (ownerData.ts).
const KEY = 'agents.device';
/** the service hands it on (it names `read_marks`; App.svelte): one of before is asked as it always was */
export const named = { on: false };
let mine = '';
export function deviceId(): string {
  if (mine) return mine;
  try { const v = localStorage.getItem(KEY); if (v && /^[A-Za-z0-9_-]{8,40}$/.test(v)) return (mine = v); } catch { /* the device keeps nothing */ }
  mine = Array.from(crypto.getRandomValues(new Uint8Array(12)), (b) => b.toString(16).padStart(2, '0')).join('');
  try { localStorage.setItem(KEY, mine); } catch { /* as above */ }
  return mine;
}
