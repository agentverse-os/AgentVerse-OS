// The logic the app shares with the service: the service's own Rust code (shared/), compiled to WebAssembly (wasm/logic
// → logic.wasm). What the service decides — whether an expression is a schedule, when it fires next, how it is named —
// the app answers with the same code, at once and without a request.
//
// The module is small (under 100 KB, in the service worker's precache) and is brought up on the first need, never at
// the start of the app. Its calls take a fraction of a millisecond and run on the main thread. Without it — WebAssembly
// switched off on the device, the file not at hand — an answer is `null`, and a caller shows what the server has said:
// the routine form names and looks ahead the saved schedule only, one being typed is shown as written and is checked on
// saving, as it always was.
//
// The contract is that of wasm/logic/src/lib.rs: a JSON request written into the module's memory, a JSON answer read
// from it; no generated bindings.
import wasmUrl from '../wasm/logic.wasm?url';
import type { CronForm } from './api';

type Exports = { memory: WebAssembly.Memory; alloc: (len: number) => number; dealloc: (ptr: number, len: number) => void; call: (ptr: number, len: number) => number };
/** What the module says of a schedule expression: not a schedule, or its form and its next firing minutes (unix
 *  seconds, soonest first; none — it does not fire within 60 days of each other). */
export type CronAnswer = { valid: false } | { valid: true; form: CronForm; next: number[] };

/** The switch of WebAssembly on this device, with no release needed: opening /agents/?wasm=off turns the modules off
 *  (the app works as it did before them), ?wasm=on — back on. Read once, when the app starts. */
const SWITCH = 'agents.wasm';
function switchedOff(): boolean {
  try {
    const q = new URLSearchParams(location.search).get('wasm');
    if (q === 'off') localStorage.setItem(SWITCH, 'off'); else if (q === 'on') localStorage.removeItem(SWITCH);
    return localStorage.getItem(SWITCH) === 'off';
  } catch { return false; }
}
export const wasmOff = typeof location === 'undefined' ? false : switchedOff();
/** After this many failures the app stops trying until it is opened anew: attempts to bring the module up that failed
 *  in a row (the file did not load), or traps inside the module since the app was opened. */
const MAX_FAILURES = 3;

const enc = new TextEncoder(); const dec = new TextDecoder();

class Logic {
  /** The module is up: its answers are at hand, synchronously. A screen reads this to redraw when it comes up. */
  ready = $state(false);
  #x: Exports | null = null;
  #loading: Promise<void> | null = null;
  /** Failed attempts to bring the module up, in a row: a success clears them. */
  #loadFailures = 0;
  /** Traps inside the module since the app was opened. Never cleared: a module that comes up and then fails on use
   *  would otherwise be brought up again and again. */
  #traps = 0;

  /** Bring the module up; safe to call any number of times. A screen that is about to need the module calls it. */
  load(): Promise<void> {
    if (this.#x || wasmOff || this.#loadFailures >= MAX_FAILURES || this.#traps >= MAX_FAILURES || typeof WebAssembly !== 'object') return Promise.resolve();
    if (this.#loading) return this.#loading;
    this.#loading = (async () => {
      try {
        const plain = async () => WebAssembly.instantiate(await (await fetch(wasmUrl)).arrayBuffer(), {});
        let src: WebAssembly.WebAssemblyInstantiatedSource;
        // compiled as it downloads, off the main thread; a browser without that, or a server that names the type
        // wrongly — the plain way
        if (typeof WebAssembly.instantiateStreaming === 'function') { try { src = await WebAssembly.instantiateStreaming(fetch(wasmUrl), {}); } catch { src = await plain(); } }
        else src = await plain();
        const x = src.instance.exports as unknown as Exports;
        if (typeof x.call !== 'function' || typeof x.alloc !== 'function' || typeof x.dealloc !== 'function' || !(x.memory instanceof WebAssembly.Memory)) throw new Error('not the logic module');
        this.#x = x; this.#loadFailures = 0; this.ready = true;
      } catch (e) { this.#loadFailures++; console.warn('logic module: not loaded —', e); }
      finally { this.#loading = null; }
    })();
    return this.#loading;
  }

  /** One request, one answer. `null` — the module is not up, or it refused the request. */
  #ask<T>(req: Record<string, unknown>): T | null {
    const x = this.#x; if (!x) return null;
    try {
      const bytes = enc.encode(JSON.stringify(req));
      const p = x.alloc(bytes.length) >>> 0;
      new Uint8Array(x.memory.buffer, p, bytes.length).set(bytes);
      const a = x.call(p, bytes.length) >>> 0;
      x.dealloc(p, bytes.length);
      // the memory may have grown during the call: the views are taken anew
      const n = new DataView(x.memory.buffer).getUint32(a, true);
      const out = dec.decode(new Uint8Array(x.memory.buffer, a + 4, n));
      x.dealloc(a, 4 + n);
      const v = JSON.parse(out) as T & { error?: string };
      if (v && typeof v === 'object' && typeof v.error === 'string') { console.warn('logic module:', v.error); return null; }
      return v;
    } catch (e) {
      // A trap inside the module. This may be the middle of a derived value being computed, where state must not be
      // written (Svelte refuses it and the screen would break instead of falling back). So the instance is dropped in a
      // plain field — whoever asks next in this pass gets `null` — and after the pass the screens are told and a fresh
      // instance is brought up, unless the module has failed too often.
      this.#x = null; this.#traps++; console.warn('logic module: failed —', e);
      queueMicrotask(() => { this.ready = false; void this.load(); });
      return null;
    }
  }

  /** A schedule expression as the service will read it: `from` — unix seconds to look ahead from, `count` — how many
   *  firing minutes to find (up to 10), `offsets` — the owner's zone as the service sent it with the routines
   *  (`[from unix, minutes ahead of UTC]`). `null` — the module is not up. Reads `ready`: an effect or a derived value
   *  that calls this runs again when the module comes up. */
  cron(expr: string, from: number, count: number, offsets: [number, number][]): CronAnswer | null {
    if (!this.ready) return null;
    return this.#ask<CronAnswer>({ op: 'cron', expr, from: Math.floor(from), count, offsets });
  }
}

export const logic = new Logic();
