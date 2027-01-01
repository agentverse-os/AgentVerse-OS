// Where the voice of a conversation sounds. The page plays it through an <audio>, which a browser lets out where the system lets out everything — and
// that is not always where a call is heard:
// - Windows lowers every sound but that of a call — by 80 %, or to nothing, as "Sound → Communications" says — while a program listens to the
//   microphone the way Chrome does (as a call), and Chrome's own sound is lowered with the rest (chromium, media/audio/win/core_audio_util_win.cc,
//   `GetMatchingOutputDeviceID`); and the stereo output of a Bluetooth headset is silent while its microphone is on. For both Chrome has the system's
//   device for calls under a name of its own, `communications`: what goes there is the call.
// - On Android the way out goes with the way in: Chrome names the loudspeaker, the earpiece and the headsets among the microphones, and the one that is
//   listened to is the one that sounds (media/base/android, `CommunicationDeviceSelector`); left alone, it takes a headset, else the loudspeaker.
// The owner's own choice stands over both. No Svelte here: read by node in the checks.

export interface Dev { kind: string; deviceId: string; label: string }
export type Role = 'system' | 'comms' | 'device' | 'speaker' | 'earpiece' | 'headset' | 'wired' | 'usb';
/** A way the voice may go: `out` — an output (`setSinkId`), `mic` — the microphone that brings it (Android). `name` — the device's own, where it has one. */
export interface Way { id: string; by: 'out' | 'mic'; role: Role; name: string }

const COMMS = 'communications';
/** As Chrome names them, in English whatever the language of the phone (`DeviceHelpers.DEVICE_NAMES`). */
const ROUTES: [string, Role][] = [['Speakerphone', 'speaker'], ['Headset earpiece', 'earpiece'], ['Bluetooth headset', 'headset'], ['Wired headset', 'wired'], ['USB audio', 'usb']];
/** "Default - Speakers (…)", "Communications - Headphones (…)": the name without what it is taken for. */
const plain = (label: string) => label.replace(/^[^-–—()]{1,40} [-–—] /u, '').trim();

/** The ways this browser has; none — it has one and does not tell of it. */
export function waysOf(devs: Dev[], canSink: boolean): Way[] {
  const outs = canSink ? devs.filter((d) => d.kind === 'audiooutput' && d.deviceId) : [];
  if (outs.length) {
    const of = (id: string) => outs.find((d) => d.deviceId === id);
    const comms = of(COMMS); const own = outs.filter((d) => d.deviceId !== 'default' && d.deviceId !== COMMS && d.label);
    // (one device is named by the system's own ways to it; without them there is nothing to choose)
    if (own.length < 2) { if (!comms) return []; own.length = 0; }
    return [...(comms ? [{ id: COMMS, by: 'out', role: 'comms', name: plain(comms.label) } as Way] : []), { id: '', by: 'out', role: 'system', name: plain(of('default')?.label ?? '') }, ...own.map((d): Way => ({ id: d.deviceId, by: 'out', role: 'device', name: d.label.trim() }))];
  }
  const routes = devs.flatMap((d): Way[] => { const r = d.kind === 'audioinput' && d.deviceId ? ROUTES.find(([l]) => l === d.label) : undefined; return r ? [{ id: d.deviceId, by: 'mic', role: r[1], name: '' }] : []; });
  return routes.length > 1 ? [{ id: '', by: 'mic', role: 'system', name: '' }, ...routes] : [];
}

/** The way the voice goes: the owner's own choice while it is there, else the system's device for calls, else as the browser has it. */
export function wayNow(ways: Way[], saved: string | null): Way | null {
  return ways.find((w) => w.id === saved) ?? ways.find((w) => w.role === 'comms') ?? ways.find((w) => w.id === '') ?? null;
}

/** What of the browser is told to the journal of the service beside the seconds of the sound: its family and its system, nothing more. */
export function kinOf(ua: string, touchPoints = 0): { browser: string; system: string } {
  const first = (l: [string, RegExp][]) => l.find(([, re]) => re.test(ua))?.[0] ?? '';
  return {
    browser: first([['Yandex', /YaBrowser/], ['Samsung Internet', /SamsungBrowser/], ['Edge', /Edg/], ['Opera', /OPR\//], ['Firefox', /Firefox|FxiOS/], ['Chrome', /Chrome|CriOS/], ['Safari', /Safari/]]),
    system: first([['Android', /Android/], ['iOS', /iPhone|iPad|iPod/], ['ChromeOS', /CrOS/], ['Windows', /Windows/], ['macOS', /Macintosh/], ['Linux', /Linux/]]).replace(/^macOS$/, touchPoints > 1 ? 'iOS' : 'macOS'),
  };
}

/** Two short notes, as a file: "test the sound". */
export function chime(rate = 24_000): Blob {
  const notes = [[660, 0, .22], [880, .18, .4]] as const; const n = Math.round(rate * .62); const b = new DataView(new ArrayBuffer(44 + n * 2));
  const word = (at: number, s: string) => [...s].forEach((c, i) => b.setUint8(at + i, c.charCodeAt(0)));
  word(0, 'RIFF'); b.setUint32(4, 36 + n * 2, true); word(8, 'WAVEfmt '); b.setUint32(16, 16, true); b.setUint16(20, 1, true); b.setUint16(22, 1, true); b.setUint32(24, rate, true); b.setUint32(28, rate * 2, true); b.setUint16(32, 2, true); b.setUint16(34, 16, true); word(36, 'data'); b.setUint32(40, n * 2, true);
  for (let i = 0; i < n; i++) {
    const t = i / rate; let v = 0;
    for (const [hz, from, len] of notes) { const x = t - from; if (x >= 0 && x < len) v += Math.sin(2 * Math.PI * hz * x) * Math.min(1, x / .012) * (1 - x / len) ** 2; }
    b.setInt16(44 + i * 2, Math.max(-1, Math.min(1, v * .4)) * 32767, true);
  }
  return new Blob([b.buffer], { type: 'audio/wav' });
}
