// The bytes of audio.wasm: the resampling filter and the speech detector that run inside the dictation worklet
// (voice.svelte.ts). A worklet has no fetch, so the page fetches the file once, keeps it and hands a copy to every
// recording, which compiles it in the audio thread.
//
// The file is small and in the service worker's precache. It is asked for in idle time once a microphone button is on
// the screen and something will use it (streaming dictation, or the empty-take skip switched on below) — never at the
// start of the app; a recording that begins before it is here, or
// with WebAssembly switched off on the device (/agents/?wasm=off), simply takes the former path.
import wasmUrl from '../wasm/audio.wasm?url';
import { wasmOff } from './logic.svelte';

/** The empty-take skip — the speech detector deciding that a take holds no speech and keeping it from the paid
 *  recognition — is off until it has been measured on real quiet speech (a thing like this is on by default only with
 *  measurements). A device switch with no release needed, like ?wasm=off: opening /agents/?vad=on turns it on on this
 *  device, ?vad=off — back off. Read once, when the app starts. Off, batch dictation is exactly what it was: no
 *  listener, no second audio context, every take is sent. The filter of streaming dictation does not depend on it. */
const VAD = 'agents.voice.vad';
function vadSwitch(): boolean {
  try {
    const q = new URLSearchParams(location.search).get('vad');
    if (q === 'on') localStorage.setItem(VAD, 'on'); else if (q === 'off') localStorage.removeItem(VAD);
    return localStorage.getItem(VAD) === 'on';
  } catch { return false; }
}
export const vadOn = typeof location === 'undefined' ? false : vadSwitch();

/** After this many recordings in a row whose worklet could not bring the module up, it is not handed over again until
 *  the app is opened anew (the same rule as logic.wasm). */
const MAX_FAILURES = 3;

let bytes: ArrayBuffer | null = null;
let loading = false;
let failures = 0;

/** The module for a recording to take, or `null` — the recording goes the former way. */
export function audioWasm(): ArrayBuffer | null { return failures >= MAX_FAILURES ? null : bytes; }

/** What a recording's worklet made of the module: up, or not. */
export function audioWasmOutcome(ok: boolean) { if (ok) failures = 0; else failures++; }

/** Fetch the module when the page is idle; safe to call any number of times. */
export function preloadAudioWasm(): void {
  if (bytes || loading || wasmOff || failures >= MAX_FAILURES || typeof WebAssembly !== 'object' || typeof fetch !== 'function') return;
  loading = true;
  const go = () => {
    fetch(wasmUrl)
      .then((r) => (r.ok ? r.arrayBuffer() : Promise.reject(new Error(`HTTP ${r.status}`))))
      .then((b) => { if (WebAssembly.validate(b)) bytes = b; else throw new Error('not a module'); })
      .catch((e) => { failures++; console.warn('audio module: not loaded —', e); })
      .finally(() => { loading = false; });
  };
  // in idle time, once; a browser without idle callbacks (Safari) fetches right away — it is one small request
  if (typeof requestIdleCallback === 'function') requestIdleCallback(go); else go();
}
