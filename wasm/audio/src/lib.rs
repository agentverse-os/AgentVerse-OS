//! audio.wasm — the sound of the Agents app inside its AudioWorklet: the microphone's blocks resampled to the
//! provider's rate through an anti-aliasing filter, and a speech detector over the same sound. No imports, no JSON, no
//! allocation: the worklet (agents/ui/src/lib/voice.svelte.ts, `WORKLET_SRC`) writes a block into a static buffer and
//! reads the answer from another. One instance serves one recording and is dropped with it, so nothing here outlives a
//! recording.
//!
//! The contract (numbers are those of wasm memory — little-endian):
//! - `init(input_rate, target_rate, flags) -> u32` — start a recording: the rate of the audio context
//!   (8000..=192000) and the rate the provider takes (8000..=48000), or 0 to listen only (the detector runs, nothing is
//!   written). `flags` bit 0 — compress long pauses in what is written (`LONG`, `HANG`, `PRE`). The answer: 1 — ready;
//!   0 — the rates are refused, and every later call does nothing until an `init` that succeeds.
//! - `input() -> *mut f32` — room for `INPUT_CAP` samples: mono, at the context's rate, in [-1, 1].
//! - `process(n) -> u32` — take the first `n` samples there (at most `INPUT_CAP`); the answer is how many Int16
//!   samples at the target rate were written at `output()`, from its start. What is written does not depend on how the
//!   sound was cut into blocks.
//! - `output() -> *const i16` — room for `OUTPUT_CAP` samples.
//! - `finish() -> u32` — the end of the recording: what pause compression still holds back is written at `output()`.
//! - `stats() -> *const u32` — eight counters: `[frames, speech, voiced, loud, zero, written, dropped, VERSION]` —
//!   the detector's 16 ms frames (256 samples at 16 kHz) so far; of them those that are not silence, those the
//!   network calls speech, those louder than the noise floor, those of digital zero; Int16 samples written in all, and
//!   left out by pause compression; the version of this contract.
//!
//! A frame is silence only when the network hears no speech in it AND its energy is near the noise floor — a whisper
//! well above the floor counts as speech even when the network misses it. The app treats a take as empty only when
//! the detector covered (almost) all of it and heard less than about 120 ms that is not silence.
//!
//! In the browser the crate is `no_std`: without an allocator and the formatting of panic messages the module is a
//! fifth smaller. A panic is a trap; the worklet then goes on without the module. The tests run with std.
#![cfg_attr(target_arch = "wasm32", no_std)]
use core::ptr::addr_of_mut;

/// The version of the contract above, the last counter of `stats()`.
pub const VERSION: u32 = 1;
/// Samples one `process` call takes: an AudioWorklet block is 128, a ScriptProcessor's up to 4096.
pub const INPUT_CAP: usize = 4096;
/// One call's output (six times a full input at most) plus everything pause compression may hold back.
pub const OUTPUT_CAP: usize = RING + MID_CAP;

const MIN_INPUT_RATE: u32 = 8000;
const MAX_INPUT_RATE: u32 = 192_000;
const MIN_TARGET_RATE: u32 = 8000;
const MAX_TARGET_RATE: u32 = 48_000;
/// The detector's rate and frame: those of earshot.
pub const DETECTOR_RATE: u32 = 16_000;
pub const FRAME: usize = 256;

// ---------- the filter ----------

/// Zero crossings of the kernel on each side, counted at the lower of the two rates. 16 give a transition band of
/// about 12 % of that rate: 48 → 16 kHz is flat to ~6.1 kHz and down more than 60 dB from 8 kHz on.
const ZEROS: f64 = 16.0;
/// The cutoff as a share of the lower Nyquist frequency: with the band above, the stop band starts right at it.
const ROLLOFF: f64 = 0.885;
/// The Kaiser window's β: about 63 dB in the stop band — far below anything a recognizer hears.
const BETA: f64 = 6.0;
/// The longest kernel: 192 kHz down to 8 kHz is 24 input samples per output, 16 zero crossings each side.
const TAPS_MAX: usize = 2 * 16 * (MAX_INPUT_RATE / MIN_TARGET_RATE) as usize;
/// Rows × taps of one resampler's table. Every common pair has a row per phase within it (44.1 → 16 kHz: 160 × 90);
/// an odd pair falls back to the nearest of as many rows as fit.
const TABLE_MAX: usize = 24_576;
const HIST: usize = TAPS_MAX + INPUT_CAP + 2;
/// The resampled block of one call: six times a full input at most (8 → 48 kHz), and a little.
const MID_CAP: usize = INPUT_CAP * 6 + 8;

/// A windowed-sinc resampler between two fixed rates, streaming. The position of every output sample on the input's
/// time line is kept as an exact fraction, so the samples it produces are the same whatever the blocks were.
pub struct Resampler {
    taps: usize,
    /// rows in the table; `exact` — one row per phase of the reduced ratio, otherwise rounded to the nearest row
    phases: usize,
    exact: bool,
    /// input samples per output sample: `step_int + step_frac / l`
    l: u64,
    step_int: usize,
    step_frac: u64,
    /// the next output's fractional position, in units of 1/l; `base` — where its window starts in `hist`
    p: u64,
    base: usize,
    len: usize,
    table: [f32; TABLE_MAX],
    hist: [f32; HIST],
}

fn gcd(a: u32, b: u32) -> u32 { if b == 0 { a } else { gcd(b, a % b) } }

/// The modified Bessel function of order zero, by its series — enough for the Kaiser window.
fn bessel_i0(x: f64) -> f64 {
    let (mut sum, mut term, q) = (1.0, 1.0, x * x / 4.0);
    let mut k = 1.0;
    while term > sum * 1e-12 { term *= q / (k * k); sum += term; k += 1.0; }
    sum
}

fn sinc(x: f64) -> f64 { if libm::fabs(x) < 1e-12 { 1.0 } else { let a = core::f64::consts::PI * x; libm::sin(a) / a } }

impl Resampler {
    /// All zero, and so are the detector's and the recording's: the instance is uninitialised memory (.bss), not
    /// hundreds of kilobytes of zeros in the file. Nothing runs before `init`.
    pub const fn new() -> Self {
        Resampler { taps: 0, phases: 0, exact: false, l: 0, step_int: 0, step_frac: 0, p: 0, base: 0, len: 0, table: [0.0; TABLE_MAX], hist: [0.0; HIST] }
    }

    /// The table for `fi` → `fo` (both within the module's ranges) and an empty history.
    pub fn init(&mut self, fi: u32, fo: u32) {
        let g = gcd(fi, fo);
        let (m, l) = ((fi / g) as u64, (fo / g) as u64);
        // the kernel is drawn at the lower rate: downsampling narrows it, upsampling keeps the input's band
        let s = (fo as f64 / fi as f64).min(1.0);
        let reach = ZEROS / s;
        let half = (libm::ceil(reach) as usize).max(1);
        let taps = (2 * half).min(TAPS_MAX);
        let (phases, exact) = if l as usize * taps <= TABLE_MAX { (l as usize, true) } else { (TABLE_MAX / taps, false) };
        let fc = ROLLOFF * s;
        let i0b = bessel_i0(BETA);
        for q in 0..phases {
            let f = q as f64 / phases as f64;
            let row = &mut self.table[q * taps..(q + 1) * taps];
            let mut sum = 0.0f64;
            for (j, v) in row.iter_mut().enumerate() {
                // tap j sits at input sample (i − half + 1 + j), the output at i + f
                let d = j as f64 - (half as f64 - 1.0) - f;
                let u = d / reach;
                let w = if libm::fabs(u) >= 1.0 { 0.0 } else { bessel_i0(BETA * libm::sqrt(1.0 - u * u)) / i0b };
                *v = (fc * sinc(fc * d) * w) as f32;
                sum += *v as f64;
            }
            // every row passes a constant unchanged: no gain ripple between phases, DC gain exactly 1
            let k = (1.0 / sum) as f32;
            for v in row.iter_mut() { *v *= k; }
        }
        self.taps = taps; self.phases = phases; self.exact = exact; self.l = l;
        self.step_int = (m / l) as usize; self.step_frac = m % l;
        // the samples before the first one are silence: the first output (at time 0) needs half − 1 of them
        self.hist[..half - 1].fill(0.0);
        self.len = half - 1; self.base = 0; self.p = 0;
    }

    /// Feed `x` (at most `INPUT_CAP` samples) and write the outputs it completes into `out`; returns how many.
    pub fn run(&mut self, x: &[f32], out: &mut [f32]) -> usize {
        let n = x.len().min(HIST - self.len);
        self.hist[self.len..self.len + n].copy_from_slice(&x[..n]);
        self.len += n;
        let taps = self.taps;
        let mut w = 0;
        while w < out.len() {
            let (start, row) = if self.exact { (self.base, self.p as usize) } else {
                let q = ((self.p * self.phases as u64 + self.l / 2) / self.l) as usize;
                if q == self.phases { (self.base + 1, 0) } else { (self.base, q) }
            };
            if start + taps > self.len { break; }
            let h = &self.table[row * taps..row * taps + taps];
            let win = &self.hist[start..start + taps];
            out[w] = h.iter().zip(win).fold(0.0f32, |a, (c, s)| a + c * s);
            w += 1;
            self.base += self.step_int;
            self.p += self.step_frac;
            if self.p >= self.l { self.p -= self.l; self.base += 1; }
        }
        // only the samples the next windows still need are kept
        let from = self.base.min(self.len);
        self.hist.copy_within(from..self.len, 0);
        self.len -= from; self.base -= from;
        w
    }
}

impl Default for Resampler { fn default() -> Self { Self::new() } }

// ---------- the detector ----------

/// earshot's score from which a frame is speech (its own suggested threshold).
const VOICED: f32 = 0.5;
/// A frame this many times the noise floor's power (10 dB) is not silence, whatever the network says.
const LOUD: f32 = 10.0;
/// How fast the floor may rise, per frame: 3 dB a second — the pace of a browser's gain control, not of speech.
const RISE: f32 = 1.011_11;
/// Below this power (−100 dBFS) a frame is digital zero: no microphone signal at all, it does not move the floor.
const ZERO: f32 = 1e-10;
/// The high-pass in front of the energy (~120 Hz at 16 kHz): handling noise and rumble are not speech.
const HP: f32 = 0.954;
/// Frames with sound after digital zero that do not touch the floor: where a stream starts (or comes back) a frame may
/// hold a few samples of sound among zeros — far quieter than the room, it would set the floor so low that the whole
/// room then reads as louder than it.
const SETTLE: u32 = 2;

pub struct Vad {
    net: earshot::Detector,
    frame: [f32; FRAME],
    n: usize,
    hp_x: f32,
    hp_y: f32,
    /// the frame power smoothed over a few frames; the floor — its running minimum, rising at `RISE` (0: not known yet)
    level: f32,
    floor: f32,
    /// frames with sound since the last digital zero
    sound: u32,
    pub frames: u32,
    pub speech: u32,
    pub voiced: u32,
    pub loud: u32,
    pub zero: u32,
}

impl Vad {
    pub const fn new() -> Self {
        Vad { net: earshot::Detector::const_default(), frame: [0.0; FRAME], n: 0, hp_x: 0.0, hp_y: 0.0, level: 0.0, floor: 0.0, sound: 0, frames: 0, speech: 0, voiced: 0, loud: 0, zero: 0 }
    }
    pub fn reset(&mut self) {
        self.net.reset();
        self.n = 0; self.hp_x = 0.0; self.hp_y = 0.0; self.level = 0.0; self.floor = 0.0; self.sound = 0;
        self.frames = 0; self.speech = 0; self.voiced = 0; self.loud = 0; self.zero = 0;
    }
    /// Sound at 16 kHz; every completed frame's verdict goes to `trim` (true — silence).
    fn feed(&mut self, x: &[f32], trim: &mut Trim) {
        for &v in x {
            self.frame[self.n] = v;
            self.n += 1;
            if self.n == FRAME { self.n = 0; let silent = self.judge(); trim.decide(silent); }
        }
    }
    /// One frame: is it silence?
    fn judge(&mut self) -> bool {
        let mut e = 0.0f32;
        for v in self.frame.iter_mut() {
            let y = HP * (self.hp_y + *v - self.hp_x);
            self.hp_x = *v; self.hp_y = y;
            e += y * y;
            // the filter may overshoot a full-scale input a little; the network takes [-1, 1]
            *v = v.clamp(-1.0, 1.0);
        }
        e /= FRAME as f32;
        let voiced = self.net.predict_f32(&self.frame) >= VOICED;
        let zero = e < ZERO;
        let mut loud = false;
        self.sound = if zero { 0 } else { self.sound.saturating_add(1) };
        if self.sound > SETTLE {
            self.level = if self.level == 0.0 { e } else { 0.5 * (self.level + e) };
            loud = self.floor > 0.0 && self.level > self.floor * LOUD;
            self.floor = if self.floor == 0.0 { self.level } else { self.level.min(self.floor * RISE) };
        }
        self.frames += 1;
        self.voiced += voiced as u32;
        self.loud += loud as u32;
        self.zero += zero as u32;
        let speech = voiced || loud;
        self.speech += speech as u32;
        !speech
    }
}

impl Default for Vad { fn default() -> Self { Self::new() } }

// ---------- pause compression ----------

/// A pause longer than this many frames (0.8 s) is compressed…
const LONG: u32 = 50;
/// …to its first `HANG` frames (160 ms after the speech) and its last `PRE` (144 ms before the next): about 0.3 s.
const HANG: u32 = 10;
const PRE: u32 = 9;
/// What compression may hold back: the 0.65 s of a pause not yet known to be long, at 48 kHz, and the output of a
/// call the detector has not judged yet.
const RING: usize = 65_536;
/// Verdicts waiting for the output they apply to (that output trails the detector by a frame at most).
const DQ: usize = 64;

/// The written stream with long pauses compressed. The output lives in a ring until the detector has judged the
/// frames it belongs to; the detector's frame k covers output samples [bound(k), bound(k + 1)).
pub struct Trim {
    on: bool,
    fo: u64,
    ring: [i16; RING],
    head: u64,
    tail: u64,
    dq: [bool; DQ],
    decided: u64,
    applied: u64,
    run: u32,
    held: u32,
    pub dropped: u64,
}

impl Trim {
    pub const fn new() -> Self { Trim { on: false, fo: 0, ring: [0; RING], head: 0, tail: 0, dq: [false; DQ], decided: 0, applied: 0, run: 0, held: 0, dropped: 0 } }
    fn reset(&mut self, on: bool, fo: u32) {
        self.on = on; self.fo = fo as u64;
        self.head = 0; self.tail = 0; self.decided = 0; self.applied = 0; self.run = 0; self.held = 0; self.dropped = 0;
    }
    fn bound(&self, k: u64) -> u64 { k * FRAME as u64 * self.fo / DETECTOR_RATE as u64 }
    fn decide(&mut self, silent: bool) {
        if !self.on { return; }
        // cannot happen (the output trails the detector by less than a frame); if it did, nothing is left out from here on
        if self.decided - self.applied >= DQ as u64 { self.on = false; return; }
        self.dq[(self.decided % DQ as u64) as usize] = silent;
        self.decided += 1;
    }
    /// Output samples into the ring.
    fn push(&mut self, x: &[f32]) {
        for &v in x {
            self.ring[(self.tail % RING as u64) as usize] = pcm16(v);
            self.tail += 1;
        }
    }
    /// Copy [from, to) of the ring to `out` from `w` on; returns the new `w`.
    fn copy(&self, from: u64, to: u64, out: &mut [i16], mut w: usize) -> usize {
        for a in from..to { if w == out.len() { break; } out[w] = self.ring[(a % RING as u64) as usize]; w += 1; }
        w
    }
    /// Apply the verdicts whose output is in; write what is kept to `out` from `w`; returns the new `w`.
    fn release(&mut self, out: &mut [i16], mut w: usize) -> usize {
        if !self.on {
            w = self.copy(self.head, self.tail, out, w);
            self.head = self.tail; self.applied = self.decided;
            return w;
        }
        while self.applied < self.decided {
            let k = self.applied;
            let end = self.bound(k + 1);
            if end > self.tail { break; }
            if !self.dq[(k % DQ as u64) as usize] {
                // speech: what the pause holds (all of a short one, the last PRE frames of a long one), then the frame
                w = self.copy(self.head, end, out, w);
                self.head = end; self.run = 0; self.held = 0;
            } else {
                self.run += 1;
                if self.held == 0 && self.run <= HANG {
                    w = self.copy(self.head, end, out, w);
                    self.head = end;
                } else {
                    self.held += 1;
                    if self.run > LONG {
                        while self.held > PRE {
                            let e = self.bound(k + 2 - self.held as u64);
                            self.dropped += e - self.head;
                            self.head = e;
                            self.held -= 1;
                        }
                    }
                }
            }
            self.applied += 1;
        }
        w
    }
    /// The end: whatever is still held or not judged yet is written.
    fn finish(&mut self, out: &mut [i16]) -> usize {
        let w = self.release(out, 0);
        let w = self.copy(self.head, self.tail, out, w);
        self.head = self.tail;
        w
    }
}

impl Default for Trim { fn default() -> Self { Self::new() } }

/// [-1, 1] → Int16 the way the worklet's own path has always done it.
fn pcm16(v: f32) -> i16 {
    let v = v.clamp(-1.0, 1.0);
    if v < 0.0 { (v * 32768.0) as i16 } else { (v * 32767.0) as i16 }
}

// ---------- one recording ----------

pub struct Audio {
    ready: bool,
    target: u32,
    /// the detector hears the main output itself when the target is its rate, otherwise its own resampler
    share: bool,
    main: Resampler,
    det: Resampler,
    vad: Vad,
    trim: Trim,
    mid: [f32; MID_CAP],
    input: [f32; INPUT_CAP],
    output: [i16; OUTPUT_CAP],
    written: u64,
    stats: [u32; 8],
}

impl Audio {
    pub const fn new() -> Self {
        Audio { ready: false, target: 0, share: false, main: Resampler::new(), det: Resampler::new(), vad: Vad::new(), trim: Trim::new(), mid: [0.0; MID_CAP], input: [0.0; INPUT_CAP], output: [0; OUTPUT_CAP], written: 0, stats: [0; 8] }
    }

    pub fn init(&mut self, input_rate: u32, target_rate: u32, flags: u32) -> bool {
        self.ready = false;
        if !(MIN_INPUT_RATE..=MAX_INPUT_RATE).contains(&input_rate) { return false; }
        if target_rate != 0 && !(MIN_TARGET_RATE..=MAX_TARGET_RATE).contains(&target_rate) { return false; }
        self.target = target_rate;
        self.share = target_rate == DETECTOR_RATE;
        if target_rate != 0 { self.main.init(input_rate, target_rate); }
        if !self.share { self.det.init(input_rate, DETECTOR_RATE); }
        self.vad.reset();
        self.trim.reset(flags & 1 != 0 && target_rate != 0, target_rate);
        self.written = 0;
        self.ready = true;
        self.count();
        true
    }

    pub fn input(&mut self) -> &mut [f32; INPUT_CAP] { &mut self.input }
    pub fn output(&self) -> &[i16; OUTPUT_CAP] { &self.output }

    /// The first `n` samples of the input; the answer is how many output samples were written.
    pub fn process(&mut self, n: usize) -> usize {
        if !self.ready { return 0; }
        let n = n.min(INPUT_CAP);
        let Audio { target, share, main, det, vad, trim, mid, input, output, .. } = self;
        let mut w = 0;
        if *target != 0 {
            let k = main.run(&input[..n], &mut mid[..]);
            if *share { vad.feed(&mid[..k], trim); }
            // the ring cannot be outgrown by its size; were it about to be, it is emptied and nothing is left out after
            if trim.tail - trim.head + k as u64 > RING as u64 { trim.on = false; w = trim.release(output, w); }
            // while the ring holds anything, the new output queues behind it: the order of the samples is kept
            if trim.on || trim.tail > trim.head { trim.push(&mid[..k]); } else { for &v in &mid[..k] { output[w] = pcm16(v); w += 1; } }
        }
        if !*share {
            let k = det.run(&input[..n], &mut mid[..]);
            vad.feed(&mid[..k], trim);
        }
        if *target != 0 && (trim.on || trim.tail > trim.head) { w = trim.release(output, w); }
        self.written += w as u64;
        self.count();
        w
    }

    /// The end of the recording: what pause compression holds back.
    pub fn finish(&mut self) -> usize {
        if !self.ready || self.target == 0 { return 0; }
        let w = self.trim.finish(&mut self.output);
        self.written += w as u64;
        self.count();
        w
    }

    fn count(&mut self) {
        let v = &self.vad;
        self.stats = [v.frames, v.speech, v.voiced, v.loud, v.zero, self.written.min(u32::MAX as u64) as u32, self.trim.dropped.min(u32::MAX as u64) as u32, VERSION];
    }
    pub fn stats(&self) -> &[u32; 8] { &self.stats }
}

impl Default for Audio { fn default() -> Self { Self::new() } }

// ---------- the module's exports ----------

/// The one recording of this instance. The worklet calls in from its one thread; nothing else touches it.
static mut AUDIO: Audio = Audio::new();
fn audio() -> &'static mut Audio { unsafe { &mut *addr_of_mut!(AUDIO) } }

#[no_mangle]
pub extern "C" fn init(input_rate: u32, target_rate: u32, flags: u32) -> u32 { audio().init(input_rate, target_rate, flags) as u32 }
#[no_mangle]
pub extern "C" fn input() -> *mut f32 { audio().input().as_mut_ptr() }
#[no_mangle]
pub extern "C" fn output() -> *const i16 { audio().output().as_ptr() }
#[no_mangle]
pub extern "C" fn process(n: u32) -> u32 { audio().process(n as usize) as u32 }
#[no_mangle]
pub extern "C" fn finish() -> u32 { audio().finish() as u32 }
#[no_mangle]
pub extern "C" fn stats() -> *const u32 { audio().stats().as_ptr() }

#[cfg(target_arch = "wasm32")]
#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! { core::arch::wasm32::unreachable() }

#[cfg(test)]
mod tests;
