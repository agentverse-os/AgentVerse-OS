// Voice: dictation settings from the server (without keys), push-to-talk recording via MediaRecorder, recognition
// on the service and text insertion at the cursor position. The button — Mic.svelte, the settings tab —
// Settings.svelte.
import { agents, type VoiceSettings, type VoicePatch, type VoiceResult } from './api';
import { t as say } from './i18n';
import { COMMANDS, LATIN, NEW_IN, PLEASE, TEXT_SAID } from './i18n/said';
import { msg, ui } from './state.svelte';
import { toast } from './toast.svelte';
import { audioWasm, audioWasmOutcome, vadOn } from './audioWasm';

class Voice {
  settings = $state<VoiceSettings | null>(null);
  loading = $state(false);
  error = $state('');
  private loaded = false;
  private failedAt = 0;
  /** There is a key for the chosen provider — the microphone button records, otherwise it
   *  leads to the settings */
  get ready() { return !!this.settings?.ready; }
  /** After a failure the next automatic attempt waits five seconds: every microphone button on the screen asks for the
   *  settings when it appears, and a service that is restarting must not be met by a stream of requests. */
  async load(force = false) {
    if (this.loading || (this.loaded && !force) || (!force && Date.now() - this.failedAt < 5000)) return;
    this.loading = true;
    try { this.settings = await agents.voice(); this.error = ''; this.loaded = true; this.failedAt = 0; } catch (e) { this.error = msg(e); this.failedAt = Date.now(); } finally { this.loading = false; }
  }
  async save(patch: VoicePatch) { this.settings = await agents.voicePut(patch); this.loaded = true; this.quietTill = 0; return this.settings; }
  /** Which voice of ElevenLabs reads while none is chosen is known once it has: the settings name it, and what is being filled in there stays as it is */
  async named() {
    if (this.settings?.provider !== 'elevenlabs' || this.settings.elevenlabs.tts_voice) return;
    try { const d = (await agents.voice()).tts?.default_voice; if (d && this.settings?.tts) this.settings.tts.default_voice = d; } catch {}
  }
  /** Read-aloud: which text is playing now (message key) and whether loading is in progress; one player per app */
  speaking = $state<string | null>(null);
  speakLoading = $state<string | null>(null);
  private audio: HTMLAudioElement | null = null;
  private url = '';
  private resolvePlay: (() => void) | null = null;
  stop() {
    if (this.audio) { try { this.audio.pause(); } catch {} this.audio = null; }
    if (this.url) { URL.revokeObjectURL(this.url); this.url = ''; }
    this.speaking = null; this.speakLoading = null;
    const r = this.resolvePlay; this.resolvePlay = null; r?.();
    this.mediaSession(false);
  }
  /** Media Session: while read-aloud is playing it can be stopped from the lock screen and the
   *  headphones */
  private mediaSession(on: boolean) {
    try {
      const ms = navigator.mediaSession; if (!ms) return;
      if (on) {
        ms.metadata = new MediaMetadata({ title: say('own.reading'), artist: 'AgentVerse Agents', artwork: [{ src: '/agents/icon-192.png', sizes: '192x192', type: 'image/png' }, { src: '/agents/icon-512.png', sizes: '512x512', type: 'image/png' }] });
        ms.playbackState = 'playing';
        for (const a of ['pause', 'stop'] as const) { try { ms.setActionHandler(a, () => this.clearQueue()); } catch {} }
        try { ms.setActionHandler('play', null); } catch {}
      } else {
        ms.playbackState = 'none'; ms.metadata = null;
        for (const a of ['pause', 'stop'] as const) { try { ms.setActionHandler(a, null); } catch {} }
      }
    } catch {}
  }
  /** Play a blob to the end (or until stop()) */
  private playBlob(key: string, blob: Blob): Promise<void> {
    return new Promise((resolve) => {
      this.stop();
      this.url = URL.createObjectURL(blob); const a = new Audio(this.url); this.audio = a; this.speaking = key;
      const done = () => { if (this.audio === a) this.stop(); else resolve(); };
      this.resolvePlay = resolve;
      a.onended = done; a.onerror = done;
      a.play().then(() => this.mediaSession(true)).catch(() => done());
    });
  }
  /** Why nothing is heard, and the way to where the voice and the key are chosen */
  tell(e: unknown) { toast(msg(e), 'bad', { label: say('voice.setup'), run: () => { ui.settingsTab = 'voice'; ui.section = 'settings'; ui.popen = false; } }); }
  /** A repeated call with the same key — stop; with another — replace (manual read-aloud interrupts the auto
   *  queue) */
  async speak(key: string, text: string): Promise<void> {
    if (this.speaking === key || this.speakLoading === key) { this.stop(); return; }
    this.clearQueue(); this.speakLoading = key;
    try {
      const blob = await agents.voiceSpeak(text); this.refused = this.quietTill = 0;
      if (this.speakLoading !== key) return;
      this.speakLoading = null;
      void this.playBlob(key, blob);   // the promise resolves when playback starts; the end — via `speaking`
    } catch (e) { this.stop(); throw e; }
  }
  /** Read-aloud as the answer goes: sentences are queued as they appear, the next one loads while the current one
   * plays; `auto` — the toggle in the composer's "Options" menu, stored in the browser */
  auto = $state<boolean>((() => { try { return localStorage.getItem('agents.autoSpeak') === '1'; } catch { return false; } })());
  setAuto(v: boolean) { this.auto = v; try { localStorage.setItem('agents.autoSpeak', v ? '1' : '0'); } catch {} if (!v) this.clearQueue(); }
  reading = $state(false);
  /** A sentence that is refused is left out, and it is said why. Two in a row — so will be the others: for a minute nothing more is asked for. */
  private refused = 0;
  private quietTill = 0;
  private queue: { key: string; text: string; blob?: Promise<Blob> }[] = [];
  private seen = new Set<string>();
  private pumping = false;
  /** A conversation by voice goes on (talk.svelte.ts): nothing is read aloud over it, and nothing is dictated — it hears that too */
  held = $state(false);
  /** How many dictation buttons are recording or recognizing now (Mic.svelte): what is said into them is about to come into a field */
  dictates = $state(0);
  enqueue(key: string, text: string) {
    if (this.held || Date.now() < this.quietTill) return;
    if (this.seen.has(key)) return; this.seen.add(key); if (this.seen.size > 1000) this.seen.clear();
    this.queue.push({ key, text }); void this.pump();
  }
  clearQueue() { this.queue = []; this.reading = false; this.stop(); }
  private async pump() {
    if (this.pumping) return; this.pumping = true; this.reading = true;
    try {
      while (this.queue.length) {
        const item = this.queue[0];
        item.blob ??= agents.voiceSpeak(item.text);
        const next = this.queue[1]; if (next && !next.blob) { next.blob = agents.voiceSpeak(next.text); next.blob.catch(() => {}); }
        let blob: Blob;
        try { blob = await item.blob; this.refused = 0; } catch (e) {
          if (this.queue[0] !== item) continue;
          this.queue.shift();
          if (!this.refused) this.tell(e);
          if (++this.refused >= 2) { this.refused = 0; this.quietTill = Date.now() + 60_000; this.queue = []; }
          continue;
        }
        if (this.queue[0] !== item) continue;
        await this.playBlob(item.key, blob);
        if (this.queue[0] === item) this.queue.shift();
      }
    } finally { this.pumping = false; this.reading = this.queue.length > 0; if (this.queue.length) void this.pump(); }
  }
}

/** Answer text without markdown for "Share" and the like: code blocks stay as text, links — "text (address)" */
export function plainText(md: string): string {
  return md
    .replace(/```[\w-]*\n?([\s\S]*?)```/g, (_m, code: string) => code.trimEnd())
    .replace(/!\[([^\]]*)\]\([^)]*\)/g, '$1')
    .replace(/\[([^\]]+)\]\(([^)\s]+)\)/g, '$1 ($2)')
    .replace(/^#{1,6}\s+/gm, '').replace(/^\s*>\s?/gm, '').replace(/^\s*[-*+]\s+/gm, '• ').replace(/^\s*\|.*\|\s*$/gm, (row) => row.trim().replace(/^\||\|$/g, '').split('|').map(c => c.trim()).join(' · '))
    .replace(/^\s*[-:| ]+\s*$/gm, '')
    .replace(/(\*\*|__)(.*?)\1/g, '$2').replace(/(\*|_)(?=\S)(.*?)(?<=\S)\1/g, '$2').replace(/`([^`]*)`/g, '$1')
    .replace(/\n{3,}/g, '\n\n').trim();
}

/** Finished sentences of the answer text from position `from`: without code blocks, the end is . ! ? … or a line break;
 *  returns the sentences, where each one ends in the text, and
 * the position up to which the text was parsed (a tail without an end mark stays for the next call or the final
 * flush) */
export function sentencesFrom(text: string, from: number): { chunks: string[]; ends: number[]; end: number } {
  const chunks: string[] = [], ends: number[] = []; let i = from; let start = from; let fence = (text.slice(0, from).match(/```/g) || []).length % 2 === 1;
  const push = (a: number, b: number) => { const t = text.slice(a, b).replace(/```[\s\S]*?```/g, ` ${say('own.code')} `).trim(); if (!fence && /[\p{L}\p{N}]{3,}/u.test(t)) { chunks.push(t); ends.push(b); } };
  while (i < text.length) {
    if (text.startsWith('```', i)) { if (!fence) push(start, i); fence = !fence; i += 3; start = i; continue; }
    const c = text[i];
    if (c === '\n' || ((c === '.' || c === '!' || c === '?' || c === '…') && (i + 1 >= text.length ? false : /\s/.test(text[i + 1])))) {
      const endAt = c === '\n' ? i : i + 1;
      if (!fence) push(start, endAt);
      i = endAt + (c === '\n' ? 1 : 0); start = i; continue;
    }
    i++;
  }
  return { chunks, ends, end: start };
}
export const voice = new Voice();

/** Recording limit — two minutes (auto-stop); shorter than 400 ms is an accidental tap,
 *  not recognized */
export const MAX_MS = 120_000;
export const MIN_MS = 400;

export function pickMime(): string {
  if (typeof MediaRecorder === 'undefined') return '';
  for (const m of ['audio/webm;codecs=opus', 'audio/webm', 'audio/mp4', 'audio/ogg;codecs=opus']) { try { if (MediaRecorder.isTypeSupported(m)) return m; } catch {} }
  return '';
}
export const canRecord = () => typeof navigator !== 'undefined' && !!navigator.mediaDevices?.getUserMedia && typeof MediaRecorder !== 'undefined';

/** Why the microphone was refused: the site permission state (Permissions API) and the browser error text → a hint
 *  key */
export async function micDenialHint(e: unknown): Promise<'blocked' | 'system' | 'device' | 'busy' | 'prompt' | 'other'> {
  const name = (e as { name?: string })?.name ?? ''; const m = e instanceof Error ? e.message : String(e);
  if (name === 'NotFoundError' || /NotFound|not found|no device/i.test(m)) return 'device';
  if (name === 'NotReadableError' || name === 'AbortError' || /NotReadable|in use|busy|could not start/i.test(m)) return 'busy';
  if (name === 'NotAllowedError' || /NotAllowed|Permission|denied/i.test(m)) {
    if (/system/i.test(m)) return 'system';
    try { const st = await navigator.permissions?.query({ name: 'microphone' as PermissionName }); if (st?.state === 'denied') return 'blocked'; } catch {}
    return 'prompt';
  }
  return 'other';
}

/** What the speech detector of audio.wasm made of a take: 'none' — it heard (almost) all of the take and no speech in
 *  it, so the take is not sent to the paid recognition; 'speech'; `null` — it cannot say, and the take goes as before.
 *  The doubt always falls on the side of sending. */
export type Heard = 'speech' | 'none' | null;
/** The detector's frame: 256 samples at 16 kHz. */
const FRAME_MS = 16;
/** Less than this much that is not silence is an empty take; the shortest word is about twice as long. */
const MIN_SPEECH_MS = 120;
/** The start of a take the detector may miss — its audio context comes up only after the recording has begun — and
 *  still judge the take. As long as the threshold above: a word that is not heard at all is not shorter than both. */
const MAX_UNHEARD_MS = 120;
/** How long the end of a batch take waits for the listener's counters once the recorder has finished; without them in
 *  time the take is sent as before. */
const EAR_WAIT_MS = 250;
/** The detector's counters (`stats()` of wasm/audio/src/lib.rs) against the length of the take, ms. */
export function heardIn(st: ArrayLike<number> | null, takeMs: number): Heard {
  if (!st || st.length < 8 || st[7] !== 1) return null;
  const frames = st[0], speech = st[1], zero = st[4];
  if (!frames || takeMs - frames * FRAME_MS > MAX_UNHEARD_MS) return null;
  // digital zero is no microphone signal at all — a muted device, one being switched, a synthetic source: not judged
  if (zero * 2 > frames) return null;
  return speech * FRAME_MS < MIN_SPEECH_MS ? 'none' : 'speech';
}

/** A light listener next to MediaRecorder for batch dictation: the dictation worklet with the detector alone. It is
 *  brought up after the recording has started and never stands in its way: whatever fails leaves it without counters,
 *  and a take without counters is sent as before. It starts no timer and is closed with the recording. */
class Ear {
  /** the counters of the whole take, once the worklet has answered `answer()` */
  stats: ArrayLike<number> | null = null;
  private ctx: AudioContext | null = null;
  private node: AudioWorkletNode | null = null;
  private src: MediaStreamAudioSourceNode | null = null;
  private closed = false;
  private failed = false;
  private replied: (() => void) | null = null;
  constructor(stream: MediaStream, wasm: ArrayBuffer) { void this.open(stream, wasm).catch(() => this.close()); }
  private async open(stream: MediaStream, wasm: ArrayBuffer) {
    const ctx = new AudioContext(); this.ctx = ctx;
    await ctx.audioWorklet.addModule(workletModule());
    if (this.closed) return;
    const node = new AudioWorkletNode(ctx, 'pcm-capture', { numberOfInputs: 1, numberOfOutputs: 0, processorOptions: { listen: true, wasm } });
    node.port.onmessage = (e) => { const d = e.data as { st?: ArrayLike<number> | null; up?: boolean } | null; if (d && typeof d === 'object' && 'up' in d) { this.stats = d.up ? d.st ?? null : null; audioWasmOutcome(!!d.up); this.replied?.(); } };
    node.onprocessorerror = () => { this.failed = true; this.replied?.(); };
    this.node = node; this.src = ctx.createMediaStreamSource(stream); this.src.connect(node);
    if (ctx.state === 'suspended') await ctx.resume();
  }
  /** The end of the take: the worklet's counters. A running worklet answers within a block or two of the audio thread —
   *  as a rule before the recorder has finished, not always. Settles on the answer, the processor failing, the context
   *  leaving "running" or the ear being closed; an ear not (yet) running is not waited for. The caller bounds the wait
   *  (`EAR_WAIT_MS`). */
  answer(): Promise<void> {
    const node = this.node, ctx = this.ctx;
    if (!node || !ctx || ctx.state !== 'running' || this.failed || this.closed) return Promise.resolve();
    return new Promise<void>((res) => {
      const end = () => { this.replied = null; ctx.removeEventListener('statechange', moved); res(); };
      const moved = () => { if (ctx.state !== 'running') end(); };
      this.replied = end; ctx.addEventListener('statechange', moved);
      try { node.port.postMessage('stop'); } catch { end(); }
    });
  }
  close() {
    this.closed = true; this.replied?.();
    try { this.src?.disconnect(); } catch {}
    try { this.node?.disconnect(); } catch {}
    const c = this.ctx; this.ctx = null; this.node = null; this.src = null;
    if (c) c.close().catch(() => {});
  }
}
const trimPauses = () => { try { return localStorage.getItem('agents.voice.trim') === '1'; } catch { return false; } };

/** One recording: the microphone is taken for the recording and released right after (the browser indicator
 *  goes off). */
export class Recorder {
  private stream: MediaStream | null = null;
  private owned = true;
  private rec: MediaRecorder | null = null;
  private chunks: Blob[] = [];
  private cancelled = false;
  private ear: Ear | null = null;
  /** The microphone is already obtained (the permission
   *  request passed) */
  micReady = false;
  mime = '';
  /** When MediaRecorder started (performance.now()): the take the detector's counters are held against */
  t0 = 0;
  /** What the detector heard in the take, once `stop()` has resolved */
  heard: Heard = null;
  async start(): Promise<void> {
    const stream = await navigator.mediaDevices.getUserMedia({ audio: { echoCancellation: true, noiseSuppression: true, autoGainControl: true } });
    // the button was released while the browser was asking for permission: access is granted and remembered, and the tracks are released right away
    // — otherwise the microphone stays "on" until a reload
    if (this.cancelled) { stream.getTracks().forEach((t) => t.stop()); return; }
    this.stream = stream; this.micReady = true; this.owned = true; this.begin();
    // the detector listens only with the empty-take skip switched on, once the recording runs, with the module at hand
    const wasm = vadOn ? audioWasm() : null;
    if (wasm && typeof AudioWorkletNode !== 'undefined' && typeof AudioContext !== 'undefined') this.ear = new Ear(stream, wasm);
  }
  /** Record a foreign stream (streaming dictation): the tracks are released by the
   *  stream owner */
  attach(stream: MediaStream) { this.stream = stream; this.owned = false; this.begin(); }
  private begin() {
    if (!this.stream) return;
    this.mime = pickMime();
    this.rec = new MediaRecorder(this.stream, this.mime ? { mimeType: this.mime } : undefined);
    this.chunks = [];
    this.rec.ondataavailable = (e) => { if (e.data.size) this.chunks.push(e.data); };
    this.rec.start(250); this.t0 = performance.now();
  }
  /** Stop and collect the recording; an empty Blob if the recording never
   *  started */
  stop(): Promise<Blob> {
    return new Promise((res) => {
      const r = this.rec;
      if (!r) { this.release(); res(new Blob()); return; }
      // the ear is asked before the recorder stops; once the recorder has finished, its answer is waited for
      // `EAR_WAIT_MS` at most — later, the take is "unknown" and is sent as before
      const takeMs = performance.now() - this.t0; const ear = this.ear; const heard = ear ? ear.answer() : null;
      const done = async () => {
        const type = this.mime || r.mimeType || 'audio/webm'; const b = new Blob(this.chunks, { type: type.split(';')[0] });
        if (heard) { let bound: ReturnType<typeof setTimeout> | undefined; await Promise.race([heard, new Promise<void>((ok) => { bound = setTimeout(ok, EAR_WAIT_MS); })]); clearTimeout(bound); }
        this.heard = heardIn(ear?.stats ?? null, takeMs); this.release(); res(b);
      };
      if (r.state === 'inactive') { done(); return; }
      r.onstop = done;
      try { r.stop(); } catch { done(); }
    });
  }
  cancel() { this.cancelled = true; try { if (this.rec && this.rec.state !== 'inactive') { this.rec.onstop = null; this.rec.stop(); } } catch {} this.release(); }
  private release() { this.ear?.close(); this.ear = null; if (this.owned) this.stream?.getTracks().forEach((t) => t.stop()); this.stream = null; this.rec = null; this.chunks = []; }
}

export const transcribe = (audio: Blob, lang = ''): Promise<VoiceResult> => agents.voiceTranscribe(audio, lang);

/** Streaming recognition: an AudioWorklet cuts the microphone into PCM16 chunks of the needed rate and sends them over
 *  WebSocket
 * to the service, which holds the connection to the provider; interim text arrives as you speak. A MediaRecorder always
 * records in parallel — if the stream did not come up or broke without a result, the same recording goes as a batch to
 * /transcribe. */
export const canStream = () => canRecord() && typeof AudioWorkletNode !== 'undefined' && typeof AudioContext !== 'undefined' && typeof WebSocket !== 'undefined';
// With audio.wasm (wasm/audio/src/lib.rs) the worklet resamples through the module's filter and runs its speech detector;
// `listen` — the detector alone, for batch dictation, nothing is cut. The module is compiled here, in the audio thread,
// from the bytes the page passed. Without them, or if the module does not come up or traps, the linear path below goes on
// exactly as before. With the module, every chunk carries the detector's counters, and on "stop" a last message says
// whether the module ran the whole recording.
const WORKLET_SRC = `class PcmCapture extends AudioWorkletProcessor {
  constructor(o) { super(); const p = o.processorOptions || {}; this.target = p.targetRate || 16000; this.chunk = Math.round(this.target * (p.chunkMs || 100) / 1000); this.ratio = sampleRate / this.target; this.pos = 0; this.last = 0; this.out = new Int16Array(this.chunk); this.n = 0; this.stopped = false;
    this.listen = !!p.listen; this.given = !!p.wasm; this.x = null;
    if (p.wasm) { try { const x = new WebAssembly.Instance(new WebAssembly.Module(p.wasm), {}).exports; if (x.init(sampleRate, this.listen ? 0 : this.target, p.trim ? 1 : 0) === 1) { this.inp = new Float32Array(x.memory.buffer, x.input(), 4096); this.ov = new Int16Array(x.memory.buffer, x.output()); this.sv = new Uint32Array(x.memory.buffer, x.stats(), 8); this.x = x; } } catch (e) { this.x = null; } }
    this.port.onmessage = (e) => { if (e.data === 'stop') { if (this.x) { try { this.put(this.x.finish()); } catch (er) { this.x = null; } } this.flush(); if (this.given) this.port.postMessage({ st: this.x ? this.sv.slice() : null, up: !!this.x }); this.stopped = true; } };
  }
  flush() { if (!this.n) return; const b = this.out.slice(0, this.n).buffer; if (this.x) this.port.postMessage({ pcm: b, st: this.sv.slice() }, [b]); else this.port.postMessage(b, [b]); this.out = new Int16Array(this.chunk); this.n = 0; }
  // the module's output, copied into the chunk being filled (no allocation per block: the audio thread must not collect garbage)
  put(w) { if (this.listen) return; const o = this.ov; for (let i = 0; i < w; i++) { this.out[this.n++] = o[i]; if (this.n >= this.chunk) this.flush(); } }
  run(ch) { const x = this.x; for (let at = 0; at < ch.length; at += 4096) { const k = Math.min(4096, ch.length - at); if (at === 0 && k === ch.length) this.inp.set(ch); else this.inp.set(ch.subarray(at, at + k)); this.put(x.process(k)); } }
  process(inputs) { if (this.stopped) return false; const ch = inputs[0] && inputs[0][0]; if (!ch || !ch.length) return true;
    if (this.x) { try { this.run(ch); return true; } catch (e) { this.x = null; } }
    if (this.listen) return true;
    // linear resampling from the context rate to the provider rate; pos — the fractional position in the current block, last — the last sample of
    // the previous one
    let pos = this.pos; const len = ch.length;
    while (pos < len) { const i = Math.floor(pos); const f = pos - i; const a = i < 0 ? this.last : ch[i]; const b = i + 1 < len ? ch[i + 1] : ch[len - 1]; let v = a + (b - a) * f; v = v < -1 ? -1 : v > 1 ? 1 : v; this.out[this.n++] = v < 0 ? v * 32768 : v * 32767; if (this.n >= this.chunk) this.flush(); pos += this.ratio; }
    this.pos = pos - len; this.last = ch[len - 1]; return true; }
}
registerProcessor('pcm-capture', PcmCapture);`;
let workletUrl = '';
function workletModule(): string { if (!workletUrl) workletUrl = URL.createObjectURL(new Blob([WORKLET_SRC], { type: 'application/javascript' })); return workletUrl; }

/** Cutting PCM16 of the needed rate from the context's Float32 blocks (linear resampling) — for the fallback path
 *  via
 * ScriptProcessorNode when the AudioWorklet did not come up (old WebViews, a headless
 * Chromium) */
export class PcmChunker {
  private pos = 0; private out: Int16Array; private n = 0; private readonly ratio: number; private readonly chunk: number;
  constructor(srcRate: number, target: number, chunkMs = 100) { this.ratio = srcRate / target; this.chunk = Math.max(1, Math.round(target * chunkMs / 1000)); this.out = new Int16Array(this.chunk); }
  feed(ch: Float32Array): ArrayBuffer[] {
    const res: ArrayBuffer[] = []; let pos = this.pos; const len = ch.length; if (!len) return res;
    while (pos < len) {
      const i = Math.floor(pos); const f = pos - i; const a = ch[i]; const b = i + 1 < len ? ch[i + 1] : a; let v = a + (b - a) * f; v = v < -1 ? -1 : v > 1 ? 1 : v;
      this.out[this.n++] = v < 0 ? v * 32768 : v * 32767;
      if (this.n >= this.chunk) { res.push(this.out.buffer as ArrayBuffer); this.out = new Int16Array(this.chunk); this.n = 0; }
      pos += this.ratio;
    }
    this.pos = pos - len; return res;
  }
  flush(): ArrayBuffer | null { if (!this.n) return null; const b = this.out.slice(0, this.n).buffer as ArrayBuffer; this.n = 0; return b; }
}

/** `heard` — what the detector made of the take, for the case it goes to /transcribe after all */
export type StreamResult = { text: string | null; blob: Blob; streamed: boolean; failed: string; heard: Heard };
export class StreamRecorder {
  private stream: MediaStream | null = null;
  private ctx: AudioContext | null = null;
  private node: AudioWorkletNode | null = null;
  private sp: ScriptProcessorNode | null = null;
  private chunker: PcmChunker | null = null;
  private src: MediaStreamAudioSourceNode | null = null;
  private ws: WebSocket | null = null;
  private fallback: Recorder | null = null;
  private finalText: string | null = null;
  private finalWait: (() => void) | null = null;
  private closed = false;     // the socket to the service is closed
  private stopping = false;   // stop()/cancel() were called: do not bring the capture up again
  private ready = false;
  /** Chunks recorded before the service's `ready` answer (connecting to the provider takes up to a second or so): they go
   *  first */
  private pending: ArrayBuffer[] = [];
  /** The detector's counters as the worklet last sent them (with every chunk); `null` — no module in this capture */
  private heardStats: ArrayLike<number> | null = null;
  /** The last interim text; `failed` — why the stream does not work (the field is empty while all is well) */
  partial = '';
  failed = '';
  rate = 0;
  constructor(private lang: string, private onPartial: (text: string) => void, provider = 'elevenlabs') { this.rate = provider === 'openai' ? 24_000 : 16_000; }
  /** The microphone is already obtained (the permission request passed); `ready` below is the service's
   *  answer that the stream is ready */
  micReady = false;
  async start(): Promise<void> {
    const stream = await navigator.mediaDevices.getUserMedia({ audio: { echoCancellation: true, noiseSuppression: true, autoGainControl: true } });
    if (this.stopping) { stream.getTracks().forEach((t) => t.stop()); return; }   // released during the permission request — access granted, the tracks go
    this.stream = stream; this.micReady = true;
    this.fallback = new Recorder(); this.fallback.attach(this.stream);
    // the capture starts right away at the provider's expected rate while the socket comes up in parallel: the first
    // words are not lost
    const assumed = this.rate; const cap = this.capture().catch((e) => { this.failed = this.failed || msg(e); });
    try { await this.open(); }
    catch (e) { this.failed = msg(e); this.pending = []; this.teardownStream(); return; }
    if (this.rate !== assumed) { this.teardownStream(); await cap; this.pending = []; void this.capture().catch((e) => { this.failed = this.failed || msg(e); }); this.ready = true; }
  }
  private open(): Promise<void> {
    return new Promise((resolve, reject) => {
      let settled = false;
      const ws = new WebSocket(agents.voiceStreamUrl(this.lang)); ws.binaryType = 'arraybuffer'; this.ws = ws;
      const timer = setTimeout(() => { if (!settled) { settled = true; reject(new Error(say('own.stream.silent'))); try { ws.close(); } catch {} } }, 12000);
      ws.onmessage = (e) => {
        let v: { kind?: string; text?: string; rate?: number } = {};
        try { v = JSON.parse(String(e.data)); } catch { return; }
        if (v.kind === 'ready') {
          const serverRate = v.rate ?? 16000;
          if (serverRate === this.rate) { for (const b of this.pending) { try { ws.send(b); } catch {} } this.pending = []; this.ready = true; }
          else { this.pending = []; this.rate = serverRate; }   // not the rate we expected: start() restarts the capture and opens sending
          if (!settled) { settled = true; clearTimeout(timer); resolve(); }
        }
        else if (v.kind === 'partial') { this.partial = v.text ?? ''; this.onPartial(this.partial); }
        else if (v.kind === 'final') { this.finalText = v.text ?? ''; this.finalWait?.(); }
        else if (v.kind === 'error') { this.failed = v.text ?? say('own.stream.broke'); if (!settled) { settled = true; clearTimeout(timer); reject(new Error(this.failed)); } this.finalWait?.(); }
      };
      ws.onerror = () => { if (!settled) { settled = true; clearTimeout(timer); reject(new Error(say('own.stream.noopen'))); } };
      ws.onclose = () => { this.closed = true; if (!settled) { settled = true; clearTimeout(timer); reject(new Error(say('own.stream.closed'))); } if (this.finalText === null && !this.failed) this.failed = say('own.stream.broke'); this.finalWait?.(); };
    });
  }
  private push(buf: ArrayBuffer) {
    if (this.failed || this.closed) return;
    if (!this.ready) { if (this.pending.length < 1200) this.pending.push(buf); return; }   // up to 2 minutes in 100 ms steps
    const ws = this.ws; if (ws && ws.readyState === WebSocket.OPEN) ws.send(buf);
  }
  /** Capture: an AudioWorklet, and if the module did not come up within 1.5 s (no support, headless) — a ScriptProcessorNode with
   *  the same cutting */
  private async capture(): Promise<void> {
    if (!this.stream || this.closed || this.stopping) return;
    const ctx = new AudioContext(); this.ctx = ctx; const rate = this.rate || 16000;
    this.src = ctx.createMediaStreamSource(this.stream);
    let worklet = false;
    if (ctx.audioWorklet && typeof AudioWorkletNode !== 'undefined') {
      try { await Promise.race([ctx.audioWorklet.addModule(workletModule()), new Promise<void>((_, rej) => setTimeout(() => rej(new Error('worklet timeout')), 1500))]); worklet = true; } catch {}
    }
    if (this.closed || this.stopping || !this.ctx) { this.teardownStream(); return; }   // stopped while waiting for the module
    if (worklet) {
      const opts = { targetRate: rate, chunkMs: 100 }; const wasm = audioWasm(); this.heardStats = null;
      // a node that will not take the module (its options cannot be passed) is made the former way
      try { this.node = new AudioWorkletNode(ctx, 'pcm-capture', { numberOfInputs: 1, numberOfOutputs: 0, processorOptions: wasm ? { ...opts, wasm, trim: trimPauses() } : opts }); }
      catch (e) { if (!wasm) throw e; this.node = new AudioWorkletNode(ctx, 'pcm-capture', { numberOfInputs: 1, numberOfOutputs: 0, processorOptions: opts }); }
      this.node.port.onmessage = (e) => {
        const d = e.data as ArrayBuffer | { pcm?: ArrayBuffer; st?: ArrayLike<number> | null; up?: boolean };
        if (d instanceof ArrayBuffer) { this.push(d); return; }
        if (!d || typeof d !== 'object') return;
        if (d.pcm instanceof ArrayBuffer) this.push(d.pcm);
        if ('up' in d) { this.heardStats = d.up ? d.st ?? null : null; audioWasmOutcome(!!d.up); } else if (d.st) this.heardStats = d.st;
      };
      this.src.connect(this.node);
    } else {
      const sp = ctx.createScriptProcessor(4096, 1, 1); this.sp = sp; const ch = new PcmChunker(ctx.sampleRate, rate, 100); this.chunker = ch;
      sp.onaudioprocess = (e) => { for (const b of ch.feed(e.inputBuffer.getChannelData(0))) this.push(b); };
      const mute = ctx.createGain(); mute.gain.value = 0;   // the processor must lead to the output, but the microphone does not go to the speakers
      this.src.connect(sp); sp.connect(mute); mute.connect(ctx.destination);
    }
    if (ctx.state === 'suspended') { try { await ctx.resume(); } catch {} }
  }
  private teardownStream() {
    try { this.node?.port.postMessage('stop'); } catch {}
    if (this.sp) { try { this.sp.onaudioprocess = null; } catch {} const tail = this.chunker?.flush(); if (tail) this.push(tail); }
    try { this.src?.disconnect(); } catch {}
    try { this.node?.disconnect(); } catch {}
    try { this.sp?.disconnect(); } catch {}
    const c = this.ctx; this.ctx = null; this.node = null; this.sp = null; this.chunker = null; this.src = null;
    if (c) { c.close().catch(() => {}); }
  }
  /** Stop: close the capture, ask for the result (up to 20 s), collect the fallback recording; the microphone is
   *  released here */
  async stop(): Promise<StreamResult> {
    const takeMs = this.fallback ? performance.now() - this.fallback.t0 : 0;
    this.stopping = true; this.teardownStream();
    const ws = this.ws;
    if (ws && ws.readyState === WebSocket.OPEN && !this.failed) {
      await new Promise<void>((res) => setTimeout(res, 120));   // the tail of chunks from the worklet
      try { ws.send(JSON.stringify({ kind: 'stop' })); } catch {}
      if (this.finalText === null && !this.failed) {
        await new Promise<void>((res) => { this.finalWait = res; setTimeout(res, 20000); });
        this.finalWait = null;
      }
    }
    try { ws?.close(); } catch {}
    this.ws = null;
    const blob = this.fallback ? await this.fallback.stop() : new Blob(); this.fallback = null;
    this.stream?.getTracks().forEach((t) => t.stop()); this.stream = null;
    // the verdict keeps the backup recording from /transcribe only with the empty-take skip switched on
    const heard = vadOn ? heardIn(this.heardStats, takeMs) : null;
    if (this.finalText !== null) return { text: this.finalText, blob, streamed: true, failed: '', heard };
    return { text: this.partial || null, blob, streamed: false, failed: this.failed || say('own.stream.noend'), heard };
  }
  cancel() {
    this.stopping = true; this.closed = true; this.teardownStream();
    try { this.ws?.close(); } catch {} this.ws = null;
    this.fallback?.cancel(); this.fallback = null;
    this.stream?.getTracks().forEach((t) => t.stop()); this.stream = null;
  }
}

/** Insertion at the cursor position with spaces around; returns the new value and the cursor position after the
 *  insertion */
export function insertAt(cur: string, sel: [number, number], piece: string): { value: string; caret: number } {
  const p = piece.trim();
  if (!p) return { value: cur, caret: sel[1] };
  const s = Math.max(0, Math.min(sel[0], cur.length)), e = Math.max(s, Math.min(sel[1], cur.length));
  const before = cur.slice(0, s), after = cur.slice(e);
  const sep1 = before && !/\s$/.test(before) ? ' ' : '';
  const sep2 = after && !/^\s/.test(after) ? ' ' : '';
  const head = before + sep1 + p;
  return { value: head + sep2 + after, caret: head.length };
}

/** Interim text of streaming dictation in the field: the region [start, end) is the inserted piece together with the spaces
 * around it; every update removes the previous region and inserts the new one by the same rule, empty text only removes. */
export type Interim = { start: number; end: number };
export function applyInterim(cur: string, sel: [number, number], region: Interim | null, piece: string): { value: string; region: Interim | null; caret: number } {
  let base = cur, s = Math.max(0, Math.min(sel[0], cur.length)), e = Math.max(s, Math.min(sel[1], cur.length));
  if (region) { const rs = Math.min(region.start, cur.length), re = Math.min(Math.max(region.end, rs), cur.length); base = cur.slice(0, rs) + cur.slice(re); s = e = rs; }
  const p = piece.trim();
  if (!p) return { value: base, region: null, caret: s };
  const r = insertAt(base, [s, e], p);
  const after = base.slice(e);
  return { value: r.value, region: { start: s, end: r.value.length - after.length }, caret: r.caret };
}

export const fmtTime = (ms: number) => { const s = Math.floor(ms / 1000); return `${Math.floor(s / 60)}:${String(s % 60).padStart(2, '0')}`; };

/** Voice command from dictation: the whole phrase is a short command, otherwise `null` (the text is inserted as is).
 * `text:` / the Russian "tekst:" at the start — forced insertion of the remainder. */
export type VoiceCommand = { kind: 'send' | 'stop' | 'allow' | 'deny' | 'clear' | 'read' | 'new'; arg?: string } | { kind: 'text'; text: string };
export function parseCommand(raw: string): VoiceCommand | null {
  const t0 = raw.trim();
  const forced = t0.match(TEXT_SAID);
  if (forced) return { kind: 'text', text: forced[1].trim() };
  const t = t0.toLowerCase().replace(/[.!?,;:…"'«»]+/g, ' ').replace(/\s+/g, ' ').trim().replace(new RegExp(`\\s*(${PLEASE})$`, 'u'), '').replace(new RegExp(`^(${PLEASE})\\s+`, 'u'), '').trim();
  if (!t || t.split(' ').length > 6) return null;
  for (const [kind, says] of Object.entries(COMMANDS) as [keyof typeof COMMANDS, string[]][]) if (says.includes(t)) return { kind };
  const m = t.match(NEW_IN);
  if (m) return { kind: 'new', arg: m[1].trim() };
  return null;
}
/** Workspace name from what was said: exact, case-insensitive, by prefix or by substring; with several matches — null */
const latin = (s: string) => s.toLowerCase().replace(/[^\p{L}\p{N}]+/gu, '').replace(/\p{Script=Cyrillic}/gu, c => LATIN[c] ?? c);
export function matchProject(spoken: string, names: string[]): string | null {
  const q = latin(spoken); if (!q) return null;
  const exact = names.filter(n => latin(n) === q); if (exact.length === 1) return exact[0];
  const starts = names.filter(n => latin(n).startsWith(q) || q.startsWith(latin(n))); if (starts.length === 1) return starts[0];
  const inc = names.filter(n => latin(n).includes(q) || q.includes(latin(n))); if (inc.length === 1) return inc[0];
  // said in Russian ("orbit api" in Cyrillic → orbitapi): a match of the first four letters
  // after transliteration
  const head = q.slice(0, 4); if (head.length === 4) { const h = names.filter(n => latin(n).startsWith(head)); if (h.length === 1) return h[0]; }
  return null;
}
