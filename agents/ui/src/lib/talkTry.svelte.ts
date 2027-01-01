// A voice is heard before it is chosen: one sentence over the very way of a conversation through the gate — the service (talk.rs), the adapter of a workspace
// (agentd voicecall/live.rs `try_voice`), OpenAI —, and only at a press. There is no microphone in it: the way out alone needs a sound of one's own beside it,
// which is a silent one. No conversation begins, nothing of a chat goes anywhere. One voice at a time on this page.
import { agents } from './api';
import { talk } from './talk.svelte';
import { gateWhy } from './talks';
import { t } from './i18n';

/** Where a voice may be tried: any chat of a workspace whose adapter runs — it is the adapter's line that is used, not the chat. */
export interface TryAt { ws: string; session: string }
/** The voice is given so long to come, and so long to say its sentence; a pause of so long after it is its end. */
const COME_MS = 15_000; const SAY_MS = 14_000; const PAUSE_MS = 900; const HEARD = 0.004;

class VoiceTry {
  /** the voice that is being heard, '' among them (the model's own); null — none */
  now = $state<string | null>(null);
  /** it speaks; before that it is on its way */
  speaks = $state(false);
  /** why the last one was not heard */
  error = $state('');
  private run = 0; private stopped: (() => void) | null = null;

  stop() { this.run++; this.stopped?.(); this.stopped = null; this.now = null; this.speaks = false; }
  /** `say` — the sentence, in the owner's language. */
  async play(at: TryAt, voice: string, say: string) {
    this.stop(); this.error = '';
    if (talk.phase !== 'off') { this.error = t('tl.voice.busy'); return; }
    const my = ++this.run; this.now = voice; const id = `${Date.now().toString(36)}-${my}`;
    const ctx = new AudioContext(); void ctx.resume();   // (inside the press: later a browser may refuse it the sound)
    const out = new Audio(); out.autoplay = true;
    const pc = new RTCPeerConnection({ bundlePolicy: 'max-bundle' }); let sock: WebSocket | null = null; let watch: ReturnType<typeof setInterval> | null = null; let late: ReturnType<typeof setTimeout> | null = null;
    let over = false;   // (it ends once: the line closes after it, and has nothing to add)
    const end = (why = '') => {
      if (over) return; over = true;
      if (late) clearTimeout(late); if (watch) clearInterval(watch);
      try { if (sock?.readyState === WebSocket.OPEN) sock.send(JSON.stringify({ do: 'try', id, event: 'end' })); sock?.close(); } catch { /* it is closed */ }
      pc.onconnectionstatechange = pc.ontrack = null; pc.close(); out.srcObject = null; void ctx.close();
      if (my === this.run) { this.stopped = null; this.now = null; this.speaks = false; this.error = why; }
    };
    this.stopped = () => end();
    late = setTimeout(() => end(t('tl.voice.silent')), COME_MS);
    // (a conversation that begins meanwhile is not talked into)
    let listen = () => {}; watch = setInterval(() => { if (talk.phase !== 'off') end(); else listen(); }, 60);
    const still = () => !over && my === this.run;
    try {
      const mute = ctx.createMediaStreamDestination(); pc.addTransceiver(mute.stream.getAudioTracks()[0], { direction: 'sendrecv', streams: [mute.stream] });
      pc.ontrack = (e) => {
        const s = e.streams[0] ?? new MediaStream([e.track]); out.srcObject = s; void out.play().catch(() => { /* the press allowed it, or nothing does */ });
        const ear = ctx.createAnalyser(); ear.fftSize = 1024; ctx.createMediaStreamSource(s).connect(ear); const wave = new Float32Array(1024); let heard = 0; const began = performance.now();
        listen = () => {
          ear.getFloatTimeDomainData(wave); let x = 0; for (const v of wave) x += v * v; const now = performance.now();
          if (Math.sqrt(x / wave.length) > HEARD) { heard = now; if (still() && !this.speaks) { this.speaks = true; if (late) clearTimeout(late); late = setTimeout(() => end(), SAY_MS); } }
          else if (heard && now - heard > PAUSE_MS && now - began > PAUSE_MS) end();
        };
      };
      pc.onconnectionstatechange = () => { if (pc.connectionState === 'connected') sock?.send(JSON.stringify({ do: 'try', id, event: 'connected' })); else if (pc.connectionState === 'failed') end(t('tl.voice.silent')); };
      await pc.setLocalDescription(await pc.createOffer());
      if (pc.iceGatheringState !== 'complete') await new Promise<void>((r) => { pc.addEventListener('icegatheringstatechange', () => { if (pc.iceGatheringState === 'complete') r(); }); setTimeout(r, 2500); });
      if (!still()) return;
      sock = new WebSocket(agents.talkWsUrl(at.ws, at.session, `try-${id}`));
      sock.onclose = () => { if (still() && !this.speaks) end(this.error || t('tl.voice.silent')); };
      sock.onmessage = (m) => {
        let v: any; try { v = JSON.parse(m.data); } catch { return; }
        if (!still()) return;
        // (an adapter of before does not say whose voice a chat has, and has no voices to try)
        if (v.ev === 'hello') { if (v.can === undefined) end(t('tl.voice.old')); else sock!.send(JSON.stringify({ do: 'try', id, voice, say, sdp: pc.localDescription?.sdp })); }
        else if (v.ev === 'error') end(String(v.message || t('tl.voice.silent')));
        else if (v.ev === 'try' && v.id === id) {
          if (v.op === 'answer') void pc.setRemoteDescription({ type: 'answer', sdp: String(v.sdp ?? '') }).catch(() => end(t('tl.voice.silent')));
          else if (v.op === 'over') end(v.cause === 'elsewhere' ? t('tl.voice.busy') : v.cause === 'consent' ? t('tl.voice.consent') : v.cause === 'day_limit' ? t('talk.end.day', { n: talk.settings?.minutes ?? 60 }) : v.cause === 'budget' ? String(v.message ?? '') : v.cause ? t('tl.gate', { why: gateWhy(v.cause, v.message, t) }) : '');
        }
      };
    } catch { if (still()) end(t('tl.voice.silent')); }
  }
}
export const voiceTry = new VoiceTry();
