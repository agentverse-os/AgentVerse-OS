// What the owner put away from the line "Workers": a worker that fell stands on the line until "×" — after it the worker is in "Work"
// only. Kept on the device, so a reload does not bring the line back: the worker's id with the number of its last event at the press. A
// worker that went on after that and fell again has written more, and stands on the line again. The newest `MAX` marks are kept.
const KEY = 'agents.workers.away';
const MAX = 200;

function read(): [string, number][] {
  try {
    const v: unknown = JSON.parse(localStorage.getItem(KEY) ?? '[]');
    if (!Array.isArray(v)) return [];
    return v.filter((x): x is [string, number] => Array.isArray(x) && x.length === 2 && typeof x[0] === 'string' && x[0].length <= 200 && Number.isSafeInteger(x[1])).slice(-MAX);
  } catch { return []; }
}
const marks = $state<{ list: [string, number][] }>({ list: read() });

/** Whether the owner put this worker away at this event of its journal, or a later one */
export function away(id: string, seq: number): boolean { const m = marks.list.find(x => x[0] === id); return !!m && seq <= m[1]; }
/** Put a worker away from the line as it stands now */
export function putAway(id: string, seq: number): void {
  marks.list = [...marks.list.filter(x => x[0] !== id), [id, seq] as [string, number]].slice(-MAX);
  try { localStorage.setItem(KEY, JSON.stringify(marks.list)); } catch { /* the mark lives while the page does */ }
}
