// The WebAssembly modules of the app built from our own Rust: `npm run wasm`, and before every `npm run dev` / `npm run
// build`. Builds the crates of ../../wasm for the browser, puts the modules into src/wasm/ (not in git — Vite gives
// them a hashed name in assets/) and refuses a module that is over its size, carries a path of the build machine, or
// does not answer.
//
// Needs the Rust toolchain with the target, once: rustup target add wasm32-unknown-unknown
import { execFileSync } from 'node:child_process';
import { copyFileSync, mkdirSync, readFileSync } from 'node:fs';
import { homedir } from 'node:os';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

const UI = resolve(dirname(fileURLToPath(import.meta.url)), '..');
const ROOT = resolve(UI, '../..');
const OUT = join(UI, 'src/wasm');
const TARGET = 'wasm32-unknown-unknown';

/** One request to a module of the JSON contract (wasm/logic/src/lib.rs): the same steps as the app's
 *  src/lib/logic.svelte.ts. */
function ask(x, req) {
  const bytes = new TextEncoder().encode(JSON.stringify(req));
  const p = x.alloc(bytes.length) >>> 0;
  new Uint8Array(x.memory.buffer, p, bytes.length).set(bytes);
  const a = x.call(p, bytes.length) >>> 0;
  x.dealloc(p, bytes.length);
  const n = new DataView(x.memory.buffer).getUint32(a, true);
  const out = new TextDecoder().decode(new Uint8Array(x.memory.buffer, a + 4, n));
  x.dealloc(a, 4 + n);
  return JSON.parse(out);
}

/** Sound through a module of the audio contract (wasm/audio/src/lib.rs) the way the worklet feeds it: blocks of 128.
 *  `gen(i)` — the i-th sample; the answer: what was written and the counters. */
function feed(x, gen, n) {
  const inp = new Float32Array(x.memory.buffer, x.input(), 128); const out = []; let i = 0;
  while (i < n) {
    const k = Math.min(128, n - i);
    for (let j = 0; j < k; j++) inp[j] = gen(i + j);
    const w = x.process(k); out.push(...new Int16Array(x.memory.buffer, x.output(), w)); i += k;
  }
  return { out, st: Array.from(new Uint32Array(x.memory.buffer, x.stats(), 8)) };
}
const rms = (a) => Math.sqrt(a.reduce((s, v) => s + v * v, 0) / a.length);
/** A deterministic quiet room: white noise at −60 dBFS. */
const room = () => { let s = 12345; return () => { s = (Math.imul(s, 1103515245) + 12345) >>> 0; return (s / 2 ** 31 - 1) * 0.0017; }; };

/** crate — the name of the built file; file — the name in src/wasm/; budget — the ceiling of its size, bytes; probe —
 *  a call or two that must come out right, or the build stops. */
const MODULES = [
  {
    crate: 'cloudos_logic', file: 'logic.wasm', budget: 150 * 1024,
    probe(x) {
      const v = ask(x, { op: 'version' });
      if (!Array.isArray(v.ops) || !v.ops.includes('cron')) throw new Error(`version: ${JSON.stringify(v)}`);
      // 2026-09-28 12:00 UTC, a clock four hours ahead: three at night is 23:00 UTC
      const c = ask(x, { op: 'cron', expr: '0 3 * * *', from: 1790596800, count: 2, offsets: [[0, 240]] });
      if (c.valid !== true || c.form?.kind !== 'daily' || c.next?.[0] !== 1790636400 || c.next?.[1] !== 1790722800) throw new Error(`cron: ${JSON.stringify(c)}`);
      if (ask(x, { op: 'cron', expr: '0 25 * * *', from: 0, count: 1 }).valid !== false) throw new Error('cron: a wrong expression passed');
      // a clock that changes: Berlin goes back an hour on 2026-10-25 at 01:00 UTC —
      // three o'clock comes at 02:00 UTC
      const d = ask(x, { op: 'cron', expr: '0 3 * * *', from: 1792843200, count: 1, offsets: [[1790000000, 120], [1792890000, 60]] });
      if (d.next?.[0] !== 1792893600) throw new Error(`cron over a change of the clocks: ${JSON.stringify(d)}`);
    },
  },
  {
    crate: 'cloudos_audio', file: 'audio.wasm', budget: 100 * 1024,
    probe(x) {
      const sine = (f, a) => (i) => a * Math.sin(2 * Math.PI * f * i / 48000);
      // a 1 kHz tone, 48 → 16 kHz: a second in, a second out at the same level
      if (x.init(48000, 16000, 0) !== 1) throw new Error('init 48000 → 16000 refused');
      const t = feed(x, sine(1000, 0.5), 48000);
      const level = rms(t.out.slice(1000)) / 32767 / (0.5 / Math.SQRT2);
      if (t.out.length < 15980 || t.out.length > 16000 || Math.abs(level - 1) > 0.01) throw new Error(`1 kHz: ${t.out.length} samples, level ${level}`);
      // 10 kHz is above the new Nyquist frequency: filtered out, not folded to 6 kHz
      x.init(48000, 16000, 0);
      const a = feed(x, sine(10000, 0.5), 24000);
      if (rms(a.out.slice(200)) / 32767 > 0.01 * 0.5 / Math.SQRT2) throw new Error('10 kHz came through');
      // listening only: digital silence and a quiet room are not speech, a sound well over the room is
      x.init(48000, 0, 0);
      const z = feed(x, () => 0, 48000).st;
      if (z[0] < 62 || z[1] !== 0 || z[4] !== z[0] || z[5] !== 0 || z[7] !== 1) throw new Error(`silence: ${z}`);
      x.init(48000, 0, 0); const r = room();
      const q = feed(x, r, 24000).st;
      if (q[0] < 31 || q[1] !== 0 || q[4] !== 0) throw new Error(`room: ${q}`);
      const s = feed(x, (i) => r() + sine(440, 0.3)(i), 24000).st;
      if (s[1] < 20) throw new Error(`a tone over the room was not heard: ${s}`);
      if (x.init(1000, 16000, 0) !== 0 || x.init(48000, 96000, 0) !== 0) throw new Error('rates out of range accepted');
    },
  },
];

// The paths of the build machine stay out of a file the browser downloads: the cargo registry and the repository are
// renamed in panic locations (the same remap scripts/release.sh gives the server binaries).
const cargoHome = process.env.CARGO_HOME || join(homedir(), '.cargo');
const flags = (process.env.RUSTFLAGS ?? '').split(/\s+/).filter(Boolean);
for (const f of [`--remap-path-prefix=${cargoHome}=/cargo`, `--remap-path-prefix=${ROOT}=/src`]) if (!flags.includes(f)) flags.push(f);

try {
  execFileSync('cargo', ['build', '--release', '--target', TARGET, '--manifest-path', join(ROOT, 'wasm/Cargo.toml')], { stdio: ['ignore', 'inherit', 'inherit'], env: { ...process.env, RUSTFLAGS: flags.join(' ') } });
} catch {
  console.error(`\nwasm: the modules were not built. Rust with the target ${TARGET} is needed: rustup target add ${TARGET}`);
  process.exit(1);
}

mkdirSync(OUT, { recursive: true });
for (const m of MODULES) {
  const built = join(ROOT, 'wasm/target', TARGET, 'release', `${m.crate}.wasm`);
  const bytes = readFileSync(built);
  if (bytes.length > m.budget) { console.error(`wasm: ${m.file} — ${bytes.length} bytes, the limit is ${m.budget}`); process.exit(1); }
  const text = bytes.toString('latin1');
  for (const secret of [homedir(), ROOT]) if (secret.length > 1 && text.includes(secret)) { console.error(`wasm: a path of the building machine got into ${m.file} (${secret})`); process.exit(1); }
  try { m.probe((await WebAssembly.instantiate(bytes, {})).instance.exports); }
  catch (e) { console.error(`wasm: ${m.file} did not pass the check — ${e?.message ?? e}`); process.exit(1); }
  copyFileSync(built, join(OUT, m.file));
  console.log(`wasm: ${m.file} — ${(bytes.length / 1024).toFixed(1)} KB`);
}
