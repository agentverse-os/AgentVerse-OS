//! The resampler against tones and noise, the detector against invented sound. No recording of a real voice is used
//! here: the speech below is a synthetic stand-in (a pulse train through formant resonators, cut into syllables), so
//! these tests prove the mechanics and the thresholds' direction, not the detector's accuracy on real speech.
//! `cargo test -- --nocapture` prints the measured numbers.
use super::*;

const PI: f64 = core::f64::consts::PI;

fn boxed() -> Box<Audio> { Box::new(Audio::new()) }

/// Run `x` through a fresh recording in blocks of the given sizes (cycled); everything written, `finish` included.
fn run_blocks(fi: u32, fo: u32, flags: u32, x: &[f32], blocks: &[usize]) -> (Vec<i16>, [u32; 8]) {
    let mut a = boxed();
    assert!(a.init(fi, fo, flags), "init {fi} → {fo}");
    let mut out = Vec::new();
    let (mut at, mut b) = (0, 0);
    while at < x.len() {
        let n = blocks[b % blocks.len()].min(x.len() - at).min(INPUT_CAP);
        a.input()[..n].copy_from_slice(&x[at..at + n]);
        let w = a.process(n);
        out.extend_from_slice(&a.output()[..w]);
        at += n; b += 1;
    }
    let w = a.finish();
    out.extend_from_slice(&a.output()[..w]);
    (out, *a.stats())
}
fn run(fi: u32, fo: u32, x: &[f32]) -> Vec<i16> { run_blocks(fi, fo, 0, x, &[128]).0 }
fn listen(fi: u32, x: &[f32]) -> [u32; 8] { run_blocks(fi, 0, 0, x, &[128]).1 }

fn tone(f: f64, amp: f64, fs: u32, secs: f64) -> Vec<f32> {
    (0..(fs as f64 * secs) as usize).map(|i| (amp * (2.0 * PI * f * i as f64 / fs as f64).sin()) as f32).collect()
}
/// Deterministic white noise of the given RMS.
struct Lcg(u64);
impl Lcg {
    fn next(&mut self) -> f64 { self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407); ((self.0 >> 11) as f64 / (1u64 << 53) as f64) * 2.0 - 1.0 }
}
fn noise(rms: f64, fs: u32, secs: f64, seed: u64) -> Vec<f32> {
    let mut g = Lcg(seed);
    // uniform in [-1, 1] has an RMS of 1/√3
    (0..(fs as f64 * secs) as usize).map(|_| (g.next() * rms * 3f64.sqrt()) as f32).collect()
}
fn db(x: f64) -> f64 { 20.0 * x.log10() }
fn rms_i16(x: &[i16]) -> f64 { (x.iter().map(|&v| (v as f64 / 32767.0).powi(2)).sum::<f64>() / x.len() as f64).sqrt() }
fn rms_f32(x: &[f32]) -> f64 { (x.iter().map(|&v| (v as f64).powi(2)).sum::<f64>() / x.len() as f64).sqrt() }
fn ms(frames: u32) -> u32 { frames * 16 }

/// Today's path, ported from the worklet's JS (`WORKLET_SRC` in voice.svelte.ts) sample for sample: linear
/// interpolation over blocks of 128, no filter.
fn linear(x: &[f32], fi: u32, fo: u32) -> Vec<f32> {
    let ratio = fi as f64 / fo as f64;
    let (mut pos, mut last, mut out) = (0.0f64, 0.0f32, Vec::new());
    for ch in x.chunks(128) {
        let len = ch.len();
        while pos < len as f64 {
            let i = pos.floor() as isize; let f = (pos - i as f64) as f32;
            let a = if i < 0 { last } else { ch[i as usize] };
            let b = if ((i + 1) as usize) < len { ch[(i + 1) as usize] } else { ch[len - 1] };
            out.push((a + (b - a) * f).clamp(-1.0, 1.0));
            pos += ratio;
        }
        pos -= len as f64; last = ch[len - 1];
    }
    out
}

/// How much a tone above the target's Nyquist frequency is let through, new filter and old path: (new dB, old dB).
fn alias_db(fi: u32, fo: u32, f: f64) -> (f64, f64) {
    let x = tone(f, 0.5, fi, 1.0);
    let y = run(fi, fo, &x);
    let old = linear(&x, fi, fo);
    let skip = 200;
    let a_in = 0.5 / 2f64.sqrt();
    (db(rms_i16(&y[skip..y.len() - skip]) / a_in), db(rms_f32(&old[skip..old.len() - skip]) / a_in))
}

// ---------- the resampler ----------

#[test]
fn a_1khz_tone_keeps_its_level_and_frequency() {
    for (fi, fo) in [(48_000, 16_000), (44_100, 16_000), (48_000, 24_000), (44_100, 24_000), (96_000, 16_000), (8_000, 16_000), (22_050, 16_000)] {
        let x = tone(1000.0, 0.5, fi, 1.0);
        let y = run(fi, fo, &x);
        let body = &y[100..y.len() - 100];
        let gain = db(rms_i16(body) / (0.5 / 2f64.sqrt()));
        // a crossing of zero upwards, counted with the fraction between the two samples around it
        let ups: Vec<f64> = body.windows(2).enumerate().filter(|(_, w)| w[0] < 0 && w[1] >= 0).map(|(i, w)| i as f64 + (-w[0] as f64) / (w[1] as f64 - w[0] as f64)).collect();
        let freq = (ups.len() - 1) as f64 * fo as f64 / (ups[ups.len() - 1] - ups[0]);
        println!("{fi} → {fo}: 1 kHz at {gain:+.3} dB, {freq:.2} Hz");
        assert!(gain.abs() < 0.1, "{fi} → {fo}: level {gain} dB");
        assert!((freq - 1000.0).abs() < 0.5, "{fi} → {fo}: frequency {freq}");
    }
}

#[test]
fn a_tone_above_the_new_nyquist_is_filtered_out() {
    // 10 kHz into 16 kHz would fold to 6 kHz — in the middle of the speech band
    let (new, old) = alias_db(48_000, 16_000, 10_000.0);
    println!("48 → 16 kHz, a 10 kHz tone: {new:.1} dB now, {old:.1} dB with linear interpolation");
    assert!(new <= -40.0, "new {new}");
    for (fi, fo, f) in [(44_100, 16_000, 10_000.0), (48_000, 24_000, 14_000.0), (44_100, 24_000, 14_000.0), (48_000, 16_000, 8_500.0), (48_000, 16_000, 12_000.0), (48_000, 16_000, 20_000.0), (48_000, 24_000, 18_000.0)] {
        let (new, old) = alias_db(fi, fo, f);
        println!("{fi} → {fo}, a {f} Hz tone: {new:.1} dB now, {old:.1} dB with linear interpolation");
        assert!(new <= -40.0, "{fi} → {fo} at {f}: {new}");
    }
    // the band edge, for the record: what is still passed below the new Nyquist
    for f in [4_000.0, 6_000.0, 7_000.0, 7_500.0] {
        let x = tone(f, 0.5, 48_000, 1.0);
        let y = run(48_000, 16_000, &x);
        println!("48 → 16 kHz, {f} Hz: {:+.2} dB", db(rms_i16(&y[200..y.len() - 200]) / (0.5 / 2f64.sqrt())));
    }
}

#[test]
fn the_dc_gain_is_one() {
    for (fi, fo) in [(48_000, 16_000), (44_100, 16_000), (48_000, 24_000), (8_000, 16_000), (47_999, 16_000)] {
        let x = vec![0.25f32; fi as usize / 2];
        let y = run(fi, fo, &x);
        let want = (0.25 * 32767.0) as i16;
        assert!(y[100..y.len() - 100].iter().all(|&v| (v - want).abs() <= 1), "{fi} → {fo}: {:?}", &y[100..110]);
    }
}

#[test]
fn the_blocks_do_not_change_the_output() {
    for (fi, fo, flags) in [(48_000, 16_000, 0), (44_100, 16_000, 0), (48_000, 24_000, 0), (44_100, 24_000, 0), (8_000, 16_000, 0), (22_050, 16_000, 0), (47_999, 16_000, 0), (48_000, 16_000, 1), (44_100, 24_000, 1)] {
        // one block of the most a call takes against blocks of 128, and against blocks of every odd size
        let mut short = noise(0.2, fi, 1.0, 7);
        short.truncate(INPUT_CAP);
        let one = run_blocks(fi, fo, flags, &short, &[INPUT_CAP]).0;
        assert_eq!(one, run_blocks(fi, fo, flags, &short, &[128]).0, "{fi} → {fo}: one block vs 128");
        assert_eq!(one, run_blocks(fi, fo, flags, &short, &[1, 7, 128, 333, 17, 1024]).0, "{fi} → {fo}: one block vs odd blocks");
        // and a few seconds with speech and pauses
        let mut long = speech_like(fi, 1.0, 0.1, 3);
        long.extend(noise(0.001, fi, 1.5, 4));
        long.extend(speech_like(fi, 1.0, 0.1, 5));
        let a = run_blocks(fi, fo, flags, &long, &[128]);
        assert_eq!(a, run_blocks(fi, fo, flags, &long, &[INPUT_CAP]), "{fi} → {fo}: 128 vs {INPUT_CAP}");
        assert_eq!(a, run_blocks(fi, fo, flags, &long, &[129, 4000, 1, 640]), "{fi} → {fo}: 128 vs odd");
    }
}

#[test]
fn the_output_length_follows_the_ratio() {
    for (fi, fo) in [(48_000u32, 16_000u32), (44_100, 16_000), (48_000, 24_000), (8_000, 16_000), (47_999, 16_000)] {
        for n in [128usize, 1000, 48_000, 100_000] {
            let y = run(fi, fo, &vec![0.0; n]);
            let want = n as f64 * fo as f64 / fi as f64;
            // the window reaches 16 periods of the lower rate ahead: that much is still unwritten when the input stops
            let reach = 16.0 * (fo as f64 / fi as f64).max(1.0);
            assert!(y.len() as f64 <= want + 1.0 && y.len() as f64 >= want - reach - 1.0, "{fi} → {fo}, {n}: {} vs {want}", y.len());
        }
    }
}

#[test]
fn rates_out_of_range_are_refused() {
    let mut a = boxed();
    for (fi, fo) in [(7_999, 16_000), (192_001, 16_000), (48_000, 7_999), (48_000, 48_001), (0, 0)] { assert!(!a.init(fi, fo, 0), "{fi} → {fo}"); }
    // refused: every call does nothing
    a.input()[..128].fill(0.5);
    assert_eq!(a.process(128), 0);
    assert_eq!(a.finish(), 0);
    assert!(a.init(192_000, 8_000, 0) && a.init(8_000, 48_000, 0) && a.init(48_000, 0, 0));
    // more than a call takes is cut to what it takes
    assert!(a.init(48_000, 48_000, 0));
    assert!(a.process(INPUT_CAP + 1000) <= INPUT_CAP);
}

// ---------- the detector ----------

/// Something like voiced speech: a pulse train at 100–140 Hz through three formants that move per syllable, cut into
/// syllables of 120–260 ms with short gaps; `level` — its RMS while sounding; over noise of `floor` RMS.
fn speech_like(fs: u32, secs: f64, level: f64, seed: u64) -> Vec<f32> { voice(fs, secs, level, 0.001, seed, false) }
/// The same shapes excited by noise instead of pulses — a whisper.
fn whisper_like(fs: u32, secs: f64, level: f64, floor: f64, seed: u64) -> Vec<f32> { voice(fs, secs, level, floor, seed, true) }

fn voice(fs: u32, secs: f64, level: f64, floor: f64, seed: u64, whisper: bool) -> Vec<f32> {
    let n = (fs as f64 * secs) as usize;
    let mut g = Lcg(seed);
    let mut raw = vec![0.0f64; n];
    let (mut at, mut phase) = (0usize, 0.0f64);
    let fsf = fs as f64;
    while at < n {
        let syl = ((0.12 + 0.14 * (g.next() * 0.5 + 0.5)) * fsf) as usize;
        let gap = ((0.03 + 0.06 * (g.next() * 0.5 + 0.5)) * fsf) as usize;
        let formants = [500.0 + 300.0 * g.next(), 1400.0 + 500.0 * g.next(), 2500.0 + 300.0 * g.next()];
        let f0 = 120.0 + 20.0 * g.next();
        let mut res = formants.map(|f| { let r = (-PI * 120.0 / fsf).exp(); (2.0 * r * (2.0 * PI * f / fsf).cos(), -r * r, 0.0f64, 0.0f64) });
        for i in 0..syl.min(n - at) {
            let env = (PI * i as f64 / syl as f64).sin().powf(0.6);
            let e = if whisper { g.next() } else {
                phase += f0 * (1.0 + 0.03 * (2.0 * PI * 5.0 * i as f64 / fsf).sin()) / fsf;
                if phase >= 1.0 { phase -= 1.0; 1.0 } else { 0.0 }
            };
            let mut y = 0.0;
            for (a1, a2, y1, y2) in res.iter_mut() { let v = e + *a1 * *y1 + *a2 * *y2; *y2 = *y1; *y1 = v; y += v; }
            raw[at + i] = y * env;
        }
        at += syl + gap;
    }
    // scaled so the sounding part has the asked RMS
    let sounding: Vec<f64> = raw.iter().copied().filter(|v| *v != 0.0).collect();
    let r = (sounding.iter().map(|v| v * v).sum::<f64>() / sounding.len().max(1) as f64).sqrt().max(1e-12);
    let bed = noise(floor, fs, secs, seed ^ 0x5a5a);
    raw.iter().zip(bed).map(|(v, b)| (v / r * level) as f32 + b).collect()
}

#[test]
fn digital_silence_is_not_speech() {
    let st = listen(48_000, &vec![0.0; 48_000 * 3]);
    println!("digital zero, 3 s: {st:?}");
    assert_eq!(st[0], 187, "frames");
    assert_eq!(st[1], 0, "speech");
    assert_eq!(st[4], st[0], "every frame is digital zero");
    assert_eq!(st[7], VERSION);
}

#[test]
fn low_noise_is_not_speech() {
    // white noise at −60 and −45 dBFS, at both common rates
    for (fs, rms, seed) in [(48_000, 0.001, 1), (48_000, 0.0056, 2), (44_100, 0.001, 3)] {
        let st = listen(fs, &noise(rms, fs, 3.0, seed));
        println!("white noise {:.0} dBFS at {fs}: {st:?} — {} ms not silence", db(rms), ms(st[1]));
        assert!(ms(st[1]) < 120, "{st:?}");
    }
    // a rumble-heavy room: noise through a low-pass, at −40 dBFS
    let mut lp = 0.0f32;
    let room: Vec<f32> = noise(0.05, 48_000, 3.0, 9).into_iter().map(|v| { lp += 0.02 * (v - lp); lp }).collect();
    let st = listen(48_000, &room);
    println!("rumble {:.0} dBFS: {st:?} — {} ms not silence", db(rms_f32(&room)), ms(st[1]));
    assert!(ms(st[1]) < 120, "{st:?}");
    // a gain control turning the room up by 3 dB a second
    let ramp: Vec<f32> = noise(0.001, 48_000, 3.0, 11).into_iter().enumerate().map(|(i, v)| v * 10f32.powf(3.0 * i as f32 / 48_000.0 / 20.0)).collect();
    let st = listen(48_000, &ramp);
    println!("noise rising 3 dB/s: {st:?} — {} ms not silence", ms(st[1]));
    assert!(ms(st[1]) < 120, "{st:?}");
}

#[test]
fn the_start_of_a_stream_does_not_set_the_floor_too_low() {
    // a capture that opens with digital zero and whose first sound falls on the last few samples of a frame: that frame
    // is far quieter than the room, and must not become the floor the whole room is then "louder" than
    for tail in [1usize, 5, 20, 60, 200] {
        // 7 frames at 16 kHz less `tail`, at 48 kHz
        let mut x = vec![0.0f32; (7 * FRAME - tail) * 3];
        x.extend(noise(0.0018, 48_000, 2.5, 61));
        let st = listen(48_000, &x);
        assert!(ms(st[1]) < 120, "sound in the last {tail} samples of a frame: {st:?}");
    }
}

#[test]
fn speech_like_sound_is_speech() {
    let mut x = noise(0.001, 48_000, 0.5, 21);
    x.extend(speech_like(48_000, 2.0, 0.1, 22));
    let st = listen(48_000, &x);
    println!("synthetic voiced speech at −20 dBFS over −60: {st:?} — {} ms not silence, {} ms by the network", ms(st[1]), ms(st[2]));
    assert!(ms(st[1]) >= 1000, "{st:?}");
    // starting at the very first frame — the floor is first set by the voice itself
    let st = listen(48_000, &speech_like(48_000, 1.5, 0.1, 23));
    println!("the same from the first frame: {st:?}");
    assert!(ms(st[1]) >= 600, "{st:?}");
    // one short word
    let mut x = noise(0.001, 48_000, 0.6, 24);
    x.extend(speech_like(48_000, 0.25, 0.05, 25));
    x.extend(noise(0.001, 48_000, 0.6, 26));
    let st = listen(48_000, &x);
    println!("one word of 250 ms: {st:?}");
    assert!(ms(st[1]) >= 120, "{st:?}");
}

#[test]
fn a_whisper_is_not_silence() {
    // 15 dB over the room and 10 dB over it; the network is not counted on here — the energy rule carries it
    for (level, floor) in [(0.0056, 0.001), (0.0032, 0.001)] {
        let mut x = noise(floor, 48_000, 0.5, 31);
        x.extend(whisper_like(48_000, 2.0, level, floor, 32));
        let st = listen(48_000, &x);
        println!("whisper at {:.0} dBFS over {:.0}: {st:?} — {} ms not silence, {} ms by the network", db(level), db(floor), ms(st[1]), ms(st[2]));
        assert!(ms(st[1]) >= 300, "{st:?}");
    }
}

// ---------- pause compression ----------

fn talk_pause_talk(pause: f64) -> Vec<f32> {
    let mut x = speech_like(48_000, 1.0, 0.1, 41);
    x.extend(noise(0.001, 48_000, pause, 42));
    x.extend(speech_like(48_000, 1.0, 0.1, 43));
    x
}

#[test]
fn a_long_pause_is_compressed_and_the_speech_is_kept() {
    let x = talk_pause_talk(2.0);
    let (plain, st0) = run_blocks(48_000, 16_000, 0, &x, &[128]);
    let (cut, st1) = run_blocks(48_000, 16_000, 1, &x, &[128]);
    println!("talk 1 s, pause 2 s, talk 1 s → {} ms written of {} ms, {} ms left out", cut.len() / 16, plain.len() / 16, st1[6] / 16);
    assert_eq!(st0[6], 0);
    assert_eq!(st1[5] as usize, cut.len());
    assert_eq!(cut.len() + st1[6] as usize, plain.len(), "every sample is written or left out");
    // the pause of 2 s (plus the syllable gaps around it) comes out near 0.3 s
    let removed = st1[6] as f64 / 16_000.0;
    assert!(removed > 1.5 && removed < 1.85, "removed {removed} s");
    // what is written is the plain output with one stretch taken out: the start and the end are the same samples
    let head = 16_000;
    assert_eq!(&cut[..head], &plain[..head], "the first second as it was");
    assert_eq!(&cut[cut.len() - 15_000..], &plain[plain.len() - 15_000..], "the last second as it was");
}

#[test]
fn a_short_pause_is_kept_whole() {
    let x = talk_pause_talk(0.6);
    let (plain, _) = run_blocks(48_000, 24_000, 0, &x, &[128]);
    let (cut, st) = run_blocks(48_000, 24_000, 1, &x, &[128]);
    assert_eq!(st[6], 0, "nothing left out");
    assert_eq!(cut, plain);
}

#[test]
fn silence_alone_is_compressed_to_its_edges() {
    let x = noise(0.001, 48_000, 3.0, 51);
    let plain = run(48_000, 16_000, &x);
    let (cut, st) = run_blocks(48_000, 16_000, 1, &x, &[128]);
    println!("3 s of room → {} ms written", cut.len() / 16);
    // the first 160 ms, and at the end whatever was still held (the last 144 ms) and not judged yet
    assert!(cut.len() < 16 * 400, "{}", cut.len());
    assert_eq!(cut.len() + st[6] as usize, plain.len());
}
