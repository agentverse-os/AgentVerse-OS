// A conversation by voice with a chat: the engine's own voice call, Claude Code's or Codex's. This page is the microphone and the loudspeaker of it: the
// sound goes between the device and Anthropic (OpenAI) by WebRTC, and through the service (agents/src/talk.rs) to the adapter of the workspace
// (agentd/src/voicecall.rs) go only the agreement about the connection, the states and the buttons. One conversation on this device at a time; it goes on
// while the owner walks through the app, and the strip of its chat (TalkStrip.svelte) — or, where that is not in sight, the bar over the app
// (TalkPlaque.svelte) — shows it.
//
// With a bot, and with a chat that goes by the gate, it is not the engine's voice but a live one of OpenAI's that the gate leads (`Voice`): it speaks under
// the bot's name, the owner is asked for it apart, and nothing else here differs.
//
// The buttons are the owner's last word, whatever the line to the server is like: "Finish" lets the microphone and the voice go at once, "Mute" is taken off
// by the owner alone; what could not be told is told when the line is back.
//
// The voice is to be heard, and its words to be seen: it goes out by the way a call does (talkOut.ts) or by the one the owner has chosen; that it does arrive
// is looked at every second; and what is said appears in the chat's feed as it is said (`telling`, `pieces`).
import { agents, type SessionInfo, type TalkSettings } from './api';
import { holdWake, dropWake } from './wakelock';
import { micDenialHint, voice } from './voice.svelte';
import { endKey, gateWhy, voiceOf, type Words } from './talks';
import { reached } from './talkText';
import { chime, kinOf, wayNow, waysOf, type Way } from './talkOut';
import { toast } from './toast.svelte';
import { t } from './i18n';

/** What is told where the conversation did not begin or broke off: at its chat, with what may be done about it. */
export interface TalkNote { ws: string; session: string; text: string; bad: boolean; act?: 'take' | 'force' | 'settings' | 'again' | 'limits' }
type How = { take?: boolean; force?: boolean };
/** Whose voice a chat is talked with: its engine's (`kind`), or — `live` — the gate's; `name` — the bot's, or the word for the agent of the chat; `bot` — it is a bot's
 *  chat; `works` — what it works on, when that is not OpenAI's: the owner is told that the talk goes there all the same. */
export interface Voice { kind: string; live?: boolean; name?: string; bot?: boolean; works?: string }
const asVoice = (v: Voice | string | undefined): Voice => (typeof v === 'object' ? v : { kind: v ?? 'claude' });

/** This page among the owner's devices: a reload is another device — the sound does not outlive the page. */
const DEVICE = typeof crypto !== 'undefined' && 'randomUUID' in crypto ? crypto.randomUUID() : Math.random().toString(36).slice(2) + Date.now().toString(36);
/** The line to the server may break — a tunnel, a lift — and the sound go on: it is looked for this long (the adapter keeps
 *  the conversation for a minute). */
const LOST_MS = 60_000;
/** One attempt to reach the server; a server that is reached and says nothing, asked every PING_MS; a conversation that has no sound
yet. */
const HELLO_MS = 8000; const PING_MS = 20_000; const DEAF_MS = 45_000; const START_MS = 45_000;
/** The sound of the other side louder than this is speech; a pause shorter than this is one inside a reply. */
const HEARD = 0.004; const PAUSE_MS = 450;
/** What is still on its way of a reply that was cut off has come by then: the loudspeaker is not kept shut for longer, whatever the engine says or does not. */
const TAIL_MS = 250; const CUT_MS = 1200;
/** The voice speaks and nothing of it has come for so many seconds: the way of the sound is made anew, once in a conversation. */
const HOLLOW_S = 4;
/** The voice says about 16 characters a second (Claude, Russian, measured); its words go a little ahead of it. Those of a reply whose sound is not told of
 *  are shown all the same. */
const PACE = 18; const LEAD = 10; const UNTOLD_MS = 1200;
const WAY_KEY = 'agents.talkOut';
/** A new connection waits so long for a microphone that is being changed: the browser may be asking the owner, who does not answer. */
const SWAP_MS = 5000;
/** The states a voice with a name has words of its own for (talk173.ts). */
const NAMED = new Set(['listening', 'hearing', 'replying', 'speaking', 'working']);
/** After a press of "Mute" what the engine says of the microphone may be from before it. */
const PRESS_MS = 2000;

export const canTalk = () => typeof window !== 'undefined' && !!window.RTCPeerConnection && !!navigator.mediaDevices?.getUserMedia && window.isSecureContext;

/** Whether an element is there for the eye: on the screen, not scrolled away, not under a pane. What opens over it for a moment — a menu,
 *  a window, a message — does not count. */
function inSight(el: Element): boolean {
  const r = el.getBoundingClientRect(); if (!r.width || !r.height) return false;
  const x = r.left + Math.min(r.width / 2, 60), y = r.top + Math.min(r.height / 2, 18);
  if (x < 0 || y < 0 || x > innerWidth || y > innerHeight) return false;
  const top = document.elementFromPoint(x, y);
  return !!top && (el.contains(top) || !!top.closest('[role="menu"], [role="dialog"], [role="listbox"], .popup, .modes, .menu, .toasts, .upd-banner, .scrim, .talk-ask'));
}

class Talk {
  phase = $state<'off' | 'connecting' | 'live' | 'ending'>('off');
  ws = $state(''); session = $state('');
  /** whose voice it is: the engine of the chat, or `live` — the gate's —, and the name that one speaks under */
  agentKind = $state('claude'); name = $state('');
  /** the engine's word: connecting, reconnecting, listening, hearing, replying, speaking */
  status = $state('connecting');
  /** the state of the chat's agent */
  agent = $state('idle');
  muted = $state(false);
  /** when the talk began (this device's clock); 0 — it is being set up */
  since = $state(0);
  /** seconds left of the day's time, once they are few */
  left = $state<number | null>(null);
  /** the line to the server is down; the sound may go on */
  lost = $state(false);
  /** another app has the microphone (a phone call); the browser waits for a touch before the voice may be heard; the voice speaks and does not come */
  taken = $state(false); deaf = $state(false); hollow = $state(false);
  /** the ways the voice may go on this device, and the one it goes: the strip lets the owner change it */
  ways = $state<Way[]>([]); way = $state<Way | null>(null);
  /** a reply of this conversation whose words are being shown as the voice says them: the event of its line, and how many characters are seen */
  telling = $state<{ seq: number; shown: number } | null>(null);
  /** what is being said and has no line yet (Codex tells it piece by piece) */
  pieces = $state<{ owner: Words | null; voice: Words | null }>({ owner: null, voice: null });
  /** how loud the side that speaks is, 0…1 */
  level = $state(0);
  note = $state<TalkNote | null>(null);
  settings = $state<TalkSettings | null>(null);
  /** the chat whose button was pressed while the conversations by voice are off: the owner is asked first (TalkConsent.svelte) */
  asking = $state<{ ws: string; session: string; voice: Voice } | null>(null);
  saving = $state(false);
  /** the conversation goes on and its strip is not in sight: the bar over the app shows it */
  unseen = $state(false);
  /** the conversation was begun from the keyboard: the focus goes to its strip */
  byKey = false;

  private by: Voice = { kind: 'claude' };
  private run = 0; private asks = 0; private byes = 0; private bye: WebSocket | null = null;
  private sock: WebSocket | null = null;
  /** how to begin, until the start is sent; the server has greeted this line; when it last said anything */
  private how: How | null = null; private greeted = false; private heardAt = 0; private pingAt = 0; private openAt = 0; private began = 0;
  /** what the engine is to be told and the line was down for */
  private unsaid: Record<string, unknown>[] = [];
  private mic: MediaStream | null = null;
  private ctx: AudioContext | null = null;
  private pc: RTCPeerConnection | null = null;
  private out: HTMLAudioElement | null = null;
  private ears: { mine: AnalyserNode | null; theirs: AnalyserNode | null } = { mine: null, theirs: null };
  private dial: unknown = null; private pressed = 0;
  private announced = 0; private ended = false; private voiced = false; private voicedAt = 0;
  /** since when the loudspeaker is shut on a reply that was cut off; 0 — it is open */
  private cutAt = 0;
  /** the words of the reply `telling` shows, when they came and since when they are said (0 — not yet); since when the voice says the present reply */
  private tale = { text: '', at: 0, from: 0 }; private replyAt = 0;
  /** the seconds of the voice: as the engine says, and as they came; how many in a row there was nothing; new connections for that */
  private sound = { spoke: 0, came: 0, empty: 0, anew: 0, blocked: false, told: false }; private last: { energy: number; secs: number } | null = null; private weighedAt = 0;
  /** when the server was asked whether it is there, before a silence of the voice is believed; 0 — it was
  not */
  private doubt = 0;
  /** the microphone the way of the voice is by (Android), '' — the browser's own; another one is taken one at a time, after the one before */
  private heardBy = ''; private swap: Promise<void> = Promise.resolve();
  private meter: ReturnType<typeof setInterval> | null = null;
  private timer: ReturnType<typeof setTimeout> | null = null;
  private lostAt = 0; private tries = 0;
  private strips = new Set<HTMLElement>(); private misses = 0;

  constructor() {
    if (typeof window === 'undefined') return;
    // the page goes — for good, or into the browser's cache of pages: the microphone goes with it, and nobody is left to talk
    window.addEventListener('pagehide', () => { if (this.phase === 'off') return; this.send({ do: 'hang_up' }); this.over(); });
    window.addEventListener('online', () => { if (this.lost) { this.tries = 0; this.open(this.run); } });
    // a call that took the sound away has ended, the page is back in sight: the voice goes on
    document.addEventListener('visibilitychange', () => { if (!document.hidden && this.phase === 'live') this.play(); });
    setInterval(() => this.tick(), 1000);
    setInterval(() => { if (this.phase !== 'off' && !document.hidden) this.look(); }, 400);
    navigator.mediaDevices?.addEventListener?.('devicechange', () => { if (this.mic) void this.findWays(this.run); });
  }

  is(ws: string, session: string) { return this.phase !== 'off' && this.ws === ws && this.session === session; }
  noteOf(ws: string, session: string) { return this.note && this.note.ws === ws && this.note.session === session ? this.note : null; }

  /** What goes on, in a word or three. */
  get words(): string {
    const st = this.phase === 'ending' ? 'ending' : this.lost ? 'lost' : this.phase === 'connecting' ? 'connecting' : this.status === 'reconnecting' ? 'reconnecting' : this.deaf ? 'deaf' : this.taken ? 'taken'
      : this.agent === 'waiting' ? 'waiting' : this.status === 'speaking' ? (this.hollow ? 'hollow' : 'speaking') : this.muted ? 'muted' : this.status === 'hearing' ? 'hearing' : this.status === 'replying' ? 'replying'
      : this.agent === 'working' || this.agent === 'starting' ? 'working' : 'listening';
    // (a voice with a name is spoken of by it: "Pilot is speaking")
    return t(`${this.name && NAMED.has(st) ? 'tl' : 'talk'}.st.${st}`, voiceOf(this.agentKind, this.name));
  }
  /** The agent is at his work, and the strip may say at what. */
  get atWork(): boolean { return this.phase === 'live' && !this.lost && !this.deaf && !this.taken && !this.muted && this.status === 'listening' && (this.agent === 'working' || this.agent === 'starting'); }
  /** The bot of this chat speaks this moment: his portrait moves as it does while he answers. */
  speaks(ws: string, sessions: (string | null | undefined)[]): boolean { return this.phase === 'live' && this.agentKind === 'live' && this.status === 'speaking' && this.ws === ws && sessions.includes(this.session); }
  get bars(): 'hear' | 'speak' | 'mute' | 'still' { return this.phase !== 'live' || this.lost || this.agent === 'waiting' ? 'still' : this.status === 'speaking' ? 'speak' : this.muted || this.taken ? 'mute' : 'hear'; }

  /** The words about a conversation, with the names of its voice. */
  private say_(key: string, more: Record<string, unknown> = {}) { return t(key, { ...voiceOf(this.agentKind, this.name), ...more }); }

  /** The button of a chat. */
  async press(ws: string, session: string, of?: Voice | string) {
    const whose = asVoice(of); const allowed = () => (whose.live ? this.settings?.live : this.settings?.on);
    this.note = null; this.rouse();
    if (!canTalk()) { this.tell(ws, session, t('talk.err.browser')); return; }
    if (!allowed()) { try { this.settings = await agents.talkGet(); } catch (e) { this.tell(ws, session, e instanceof Error ? e.message : String(e)); return; } }
    if (!allowed()) { this.asking = { ws, session, voice: whose }; return; }
    await this.start(ws, session, {}, whose);
  }
  /** "Turn on and talk": the owner has read what it means. */
  async allow() {
    const a = this.asking; if (!a || this.saving) return; this.saving = true; this.rouse();
    try { this.settings = await agents.talkPut(a.voice.live ? { live: true } : { on: true }); this.asking = null; }
    catch (e) { this.asking = null; this.tell(a.ws, a.session, e instanceof Error ? e.message : String(e)); return; }
    finally { this.saving = false; }
    await this.start(a.ws, a.session, {}, a.voice);
  }

  async start(ws: string, session: string, how: How = {}, of?: Voice | string) {
    if (this.is(ws, session)) return; const whose = asVoice(of);
    const ask = ++this.asks;
    if (this.phase !== 'off') { if (!how.take) { this.tell(ws, session, t('talk.err.elsewhere'), true, 'take'); return; } await this.end(); if (ask !== this.asks) return; }
    // (the farewell to the last one, still on its way, would come as this device's newer line — and take the new conversation's frames with it)
    const my = ++this.run; this.byes++; this.bye?.close(); this.bye = null;
    this.by = whose;
    Object.assign(this, { ws, session, agentKind: whose.live ? 'live' : whose.kind, name: whose.live ? whose.name || t('tl.agent') : '', phase: 'connecting', status: 'connecting', agent: 'idle', muted: false, since: 0, left: null, lost: false, taken: false, deaf: false, hollow: false, level: 0, note: null, unseen: false, telling: null, pieces: { owner: null, voice: null } });
    this.how = how; this.unsaid = []; this.misses = 0; this.began = 0; this.swap = Promise.resolve(); this.sound = { spoke: 0, came: 0, empty: 0, anew: 0, blocked: false, told: false }; this.last = null; this.weighedAt = performance.now(); this.doubt = 0;
    holdWake('talk'); voice.clearQueue(); voice.held = true;   // an answer read aloud would talk into the conversation
    this.rouse();
    try { if (!(await this.listenTo(my))) return; } catch (e) {
      if (my !== this.run) return;
      const why = await micDenialHint(e);
      if (my === this.run) this.over(why === 'blocked' ? t('voice.noMicBlocked') : why === 'system' ? t('voice.noMicSystem') : why === 'device' ? t('voice.noMicDevice') : why === 'busy' ? t('voice.micBusy') : t('voice.noMic'));
      return;
    }
    this.meter = setInterval(() => this.listen(), 60); this.began = Date.now();
    this.open(my);
  }

  /** The sound of the page begins inside the press itself: a browser may refuse it to what comes after an answer from the network. (This one only listens —
   *  how loud either side is —, and has no output of its own where the browser knows how: one that is open before the microphone is what Windows
   *  lowers, and Chrome's sounds are lowered together.) */
  private rouse() { try { this.ctx ??= new AudioContext({ sinkId: { type: 'none' } } as AudioContextOptions); void this.ctx.resume(); } catch { try { this.ctx ??= new AudioContext(); void this.ctx.resume(); } catch { /* without it there is no microphone either: said there */ } } }
  /** The microphone of conversation `my`, with the voice of the loudspeaker taken out of it. One that goes away in the middle — a headset
   *  switched off — is changed for the one there is now; none — the conversation is over. False — it was over while the owner was asked. */
  private async listenTo(my: number): Promise<boolean> {
    const by = this.saved(); const ask = (id = '') => navigator.mediaDevices.getUserMedia({ audio: { echoCancellation: true, noiseSuppression: true, autoGainControl: true, ...(id ? { deviceId: { exact: id } } : {}) } });
    // (the microphone the owner's way goes by may be gone: the one there is, then)
    let id = by?.by === 'mic' ? by.id : ''; const mic = id ? await ask(id).catch(() => { id = ''; return ask(); }) : await ask();
    if (my !== this.run) { mic.getTracks().forEach((x) => x.stop()); return false; }
    this.drop(); this.heardBy = id; this.mic = mic; this.taken = false; this.ears.mine = this.ear(mic); if (this.muted) this.quiet(true);
    const track = mic.getAudioTracks()[0]; const mine = () => my === this.run && this.mic === mic;
    track.addEventListener('mute', () => { if (mine()) this.taken = true; });
    track.addEventListener('unmute', () => { if (mine()) { this.taken = false; this.play(); } });
    track.addEventListener('ended', async () => {
      if (mine()) await this.relisten(my, () => this.mic === mic);
    });
    void this.findWays(my);
    return true;
  }
  /** Another microphone in the middle of the conversation, if it is still wanted when its turn comes (`still`): one at a time — of two asked for at once one
   *  would stay on, nobody's —, and a connection being made waits for it (`offer`). None — the conversation is over. */
  private relisten(my: number, still: () => boolean): Promise<void> {
    return (this.swap = this.swap.then(async () => {
      if (my !== this.run || this.phase === 'off' || !still()) return;
      // the old one goes first: a phone lets the sound out by the microphone that is listened to, and a second one beside it changes nothing
      this.drop();
      try { if (await this.listenTo(my)) await this.pc?.getSenders()[0]?.replaceTrack(this.mic!.getAudioTracks()[0]); }
      catch { if (my === this.run) { this.send({ do: 'hang_up' }); this.over(t('talk.end.sound'), 'again'); } }
    }));
  }
  private drop() { this.mic?.getTracks().forEach((x) => x.stop()); }

  /** The button "Finish": the microphone and the voice are let go at once; resolves when the conversation is over — for everybody who has asked: the second press of
   *  "Move it here" that did not wait for the end the first one had asked for began the new conversation inside of the old one, whose end then took it along */
  end(): Promise<void> { return (this.ending ??= this.finish().finally(() => { this.ending = null; })); }
  private ending: Promise<void> | null = null;
  private async finish() {
    if (this.phase === 'off' || this.phase === 'ending') return;
    const my = this.run; const { ws, session } = this;
    this.report(); this.still();
    if (this.how) { this.over(); return; }   // nothing was asked of the server yet
    if (!this.greeted) { this.over(); this.farewell(ws, session); return; }
    this.phase = 'ending'; this.send({ do: 'hang_up' });
    for (let i = 0; i < 60 && my === this.run; i++) await new Promise((r) => setTimeout(r, 50));
    if (my === this.run) this.over();
  }
  /** A conversation ended while the line was down: the server is told as soon as it hears again, for the minute it would keep
  it. */
  private farewell(ws: string, session: string) {
    const my = ++this.byes; const until = Date.now() + LOST_MS; let done = false;
    const go = () => {
      if (done || my !== this.byes || Date.now() > until) return;
      const s = this.bye = new WebSocket(agents.talkWsUrl(ws, session, DEVICE)); let closed = false;
      const again = () => { if (closed) return; closed = true; clearTimeout(late); if (this.bye === s) this.bye = null; if (!done) setTimeout(go, 3000); };
      const late = setTimeout(() => { try { s.close(); } catch { /* it never opened */ } again(); }, HELLO_MS);
      s.onmessage = (m) => {
        let v: any; try { v = JSON.parse(m.data); } catch { return; }
        if (v.ev === 'hello' && v.mine && my === this.byes) s.send(JSON.stringify({ do: 'hang_up' }));
        else if (v.ev === 'hello' || (v.ev === 'state' && v.phase === 'idle')) { done = true; s.close(); }
      };
      s.onclose = again;
    };
    go();
  }

  mute(on = !this.muted) { this.pressed = Date.now(); this.quiet(on); this.say({ do: 'mute', muted: on }); }
  private quiet(on: boolean) { this.muted = on; this.mic?.getAudioTracks().forEach((x) => { x.enabled = !on; }); }
  /** The engine's word about the microphone. It may take it — asked for that aloud —, never give back what the owner took: such a word was on
   *  its way when the button was pressed, or was kept by the server while the line was down. */
  private muteWord(on: boolean) {
    if (on === this.muted || Date.now() - this.pressed < PRESS_MS) return;
    if (on) this.quiet(true); else this.mute(true);
  }

  // ---- the line to the server ----

  private send(o: Record<string, unknown>) { if (this.sock?.readyState === WebSocket.OPEN) this.sock.send(JSON.stringify(o)); }
  /** What the engine must hear, now or once the line is back: it waits for the word that a reply was heard, or that the sound is lost. */
  private say(o: Record<string, unknown>) { if (this.greeted) this.send(o); else if (this.unsaid.length < 64) this.unsaid.push(o); }
  private line(event: string, more: Record<string, unknown> = {}) { this.say({ do: 'line', dial: this.dial, line: { event, ...more } }); }

  private open(my: number) {
    if (this.timer) clearTimeout(this.timer); this.timer = null; this.leave();
    const sock = this.sock = new WebSocket(agents.talkWsUrl(this.ws, this.session, DEVICE)); this.openAt = Date.now();
    sock.onmessage = (m) => { if (my !== this.run || sock !== this.sock) return; this.heardAt = Date.now(); let v: any; try { v = JSON.parse(m.data); } catch { return; } this.hear(v); };
    sock.onclose = () => { if (my === this.run && sock === this.sock) this.broke(my); };
  }
  /** The present line is let go; what may still come through it is not heard. */
  private leave() { const s = this.sock; this.sock = null; this.greeted = false; if (s) { s.onclose = s.onmessage = null; try { s.close(); } catch { /* it is closed */ } } }
  private broke(my: number) {
    this.leave();
    if (this.phase === 'ending') { this.over(); return; }
    if (this.how) { this.over(t('talk.err.line'), 'again'); return; }
    if (!this.lost) { this.lost = true; this.lostAt = Date.now(); this.tries = 0; }
    this.timer = setTimeout(() => { if (my === this.run) this.open(my); }, Math.min(5000, 500 * 2 ** this.tries++));
  }
  /** Every second: nothing is waited for without an end. */
  private tick() {
    if (this.phase === 'off') return;
    const now = Date.now();
    if (this.lost && now - this.lostAt > LOST_MS) { this.over(t('talk.end.lost'), 'again'); return; }
    if (this.phase === 'connecting' && !this.lost && this.began && now - this.began > START_MS) { this.send({ do: 'hang_up' }); this.over(this.say_('talk.err.slow'), 'again'); return; }
    if (this.phase === 'live') void this.weigh(this.run);
    if (!this.sock) return;
    if (!this.greeted) { if (now - this.openAt > HELLO_MS) this.broke(this.run); return; }
    if (now - this.heardAt > DEAF_MS) { this.broke(this.run); return; }
    if (now - this.pingAt >= PING_MS) { this.pingAt = now; this.send({ do: 'ping' }); }
  }

  private hear(v: any) {
    switch (v.ev) {
      case 'hello': {
        this.greeted = true; this.lost = false; this.agent = String(v.agent ?? 'idle');
        if (this.how) { const { take, force } = this.how; this.how = null; this.send({ do: 'start', take: !!take, force: !!force }); return; }
        // it ended while the line was down
        if (!v.mine) { this.over(t('talk.end.lost'), 'again'); return; }
        // (first what the server knew, then what it has missed)
        if (v.state) this.state(v.state);
        const words = this.unsaid; this.unsaid = []; for (const w of words) this.send(w);
        break;
      }
      case 'state': this.state(v); break;
      case 'sound': void this.wire(v); break;
      case 'words': if (v.who === 'owner' || v.who === 'voice') this.pieces[v.who as 'owner' | 'voice'] = { who: v.who, text: String(v.text ?? ''), from: Number(v.from) || 0 }; break;
      case 'agent': this.agent = String(v.status ?? 'idle'); break;
      case 'limit':
        if (v.why) this.over(v.why === 'budget' ? String(v.message ?? '') : t(v.why === 'day' ? 'talk.end.day' : 'talk.end.silence', { n: this.settings?.minutes ?? 60 }), v.why === 'day' ? 'settings' : v.why === 'budget' ? 'limits' : 'again', v.why === 'budget');
        else if (typeof v.left === 'number') this.left = v.left;
        break;
      case 'error':
        // (the server is starting: in the middle of a conversation the line is looked for again — the socket closes
        // next)
        if (v.code === 'core' && !v.for_good && this.lost) return;
        this.refused(v); break;
    }
  }

  private refused(v: { code?: string; message?: string; minutes?: number }) {
    // the owner's word for it was taken back meanwhile — on another device: he is asked again
    if (v.code === 'consent') { const { ws, session, by } = this; this.over(); this.settings = null; this.asking = { ws, session, voice: by }; return; }
    const words: Record<string, () => [string, TalkNote['act']?]> = {
      off: () => [t('talk.err.off'), 'settings'], busy: () => [t('talk.err.busy')], background: () => [t('talk.err.background'), 'force'], route: () => [this.say_('talk.err.route')], proxy: () => [t('talk.err.proxy')], terminal: () => [t('talk.err.terminal')],
      not_enabled: () => [this.say_('talk.err.notEnabled')], day_limit: () => [t('talk.end.day', { n: v.minutes ?? 60 }), 'settings'], elsewhere: () => [t('talk.err.elsewhere'), 'take'], budget: () => [v.message || t('talk.err.line'), 'limits'], changed: () => [t('tl.err.changed'), 'again'],
    };
    const [text, act] = words[v.code ?? '']?.() ?? [v.message || t('talk.err.line')];
    this.over(text, act);
  }

  private state(v: any) {
    if (v.phase === 'calling') {
      this.status = String(v.status ?? 'connecting');
      const begins = !!v.since && !this.since;
      if (begins) this.since = Date.now();
      if (this.phase !== 'ending') this.phase = this.since ? 'live' : 'connecting';
      // (pressed while it was being set up: the engine had nobody to hear it from)
      if (begins && this.muted) this.mute(true); else if (typeof v.muted === 'boolean' && this.since) this.muteWord(v.muted);
    } else if (v.phase === 'idle') {
      const e = this.phase === 'ending' ? null : endKey(v.end, v.refusal);
      if (!e) { this.over(); return; }
      if (e.key === 'gate') { this.over(t('tl.gate', { why: gateWhy(e.cause, e.message, t) }), ['gate_down', 'gate_refused'].includes(e.cause) ? 'again' : undefined); return; }
      if (e.key === 'content') { this.over(t('tl.end.content'), 'again'); return; }
      this.over(this.say_(`talk.end.${e.key}`, { cause: e.cause }), ['idle', 'gone', 'sound', 'dial', 'again', 'overloaded', 'long', 'stopped', 'other'].includes(e.key) ? 'again' : undefined, e.key !== 'idle' && e.key !== 'long');
    }
  }

  /** The microphone and the voice, let go. */
  private still() { this.whole(); if (this.meter) clearInterval(this.meter); this.meter = null; this.level = 0; this.hush(); this.mic?.getTracks().forEach((x) => x.stop()); this.mic = null; this.ears = { mine: null, theirs: null }; }
  /** The conversation is over on this device: nothing of it stays open. */
  private over(text = '', act?: TalkNote['act'], bad = true) {
    const { ws, session } = this; this.report(); const my = ++this.run;
    // (the lines of what was being said come with the end of the conversation, through the chat's own line)
    setTimeout(() => { if (my === this.run) this.pieces = { owner: null, voice: null }; }, 2500);
    if (this.timer) clearTimeout(this.timer); this.timer = null;
    this.leave(); this.still(); this.how = null; this.unsaid = [];
    void this.ctx?.suspend(); void dropWake('talk'); voice.held = false;
    Object.assign(this, { phase: 'off', lost: false, left: null, unseen: false, taken: false, deaf: false, hollow: false });
    if (text) this.tell(ws, session, text, bad, act);
  }
  private tell(ws: string, session: string, text: string, bad = true, act?: TalkNote['act']) {
    const note: TalkNote = { ws, session, text, bad, act }; this.note = note;
    // its chat is not on the screen: over its field the owner would find it hours later
    setTimeout(() => { if (this.note?.text === text && ![...document.querySelectorAll('[data-talk-note]')].some(inSight)) toast(text, bad ? 'bad' : 'info'); }, 200);
  }

  // ---- what of it is in sight ----

  /** A strip of the conversation stands in the page (TalkStrip.svelte); the return takes it back. */
  strip(el: HTMLElement) { this.strips.add(el); this.look(); return () => { this.strips.delete(el); this.look(); }; }
  /** The microphone is never on without a sign of it: a strip that is scrolled away, or lies under a pane, is none. Looked at twice: what
   *  moves is not gone yet. */
  private look() {
    if (this.phase === 'off' || [...this.strips].some(inSight)) { this.misses = 0; this.unseen = false; }
    else if (++this.misses >= 2) this.unseen = true;
  }

  // ---- the sound ----

  private ear(s: MediaStream) { const a = this.ctx!.createAnalyser(); a.fftSize = 1024; this.ctx!.createMediaStreamSource(s).connect(a); return a; }
  private hush() { const pc = this.pc; this.pc = null; if (pc) { pc.onconnectionstatechange = pc.ontrack = null; pc.close(); } if (this.out) this.out.srcObject = null; this.ears.theirs = null; }
  /** The voice through the loudspeaker; a browser that wants a touch first gets it from the next one. */
  private play() {
    const a = this.out; if (!a?.srcObject) return;
    a.play().then(() => { this.deaf = false; }, (e) => {
      if (e?.name !== 'NotAllowedError' || !a.srcObject) return;
      this.deaf = true; this.sound.blocked = true; window.addEventListener('pointerdown', () => this.play(), { once: true, capture: true });
    });
  }

  /** What the engine says about the sound: a connection to make, the answer to the offer, where the replies begin and end. Of a connection
   *  that is not the present one any more nothing is heard. */
  private async wire(v: any) {
    const l = v.line ?? {}; const my = this.run;
    if (this.phase === 'ending') return;
    if (l.op === 'open') {
      const dial = this.dial = v.dial; if (l.muted === true) this.quiet(true);
      const mine = () => my === this.run && dial === this.dial;
      try { const sdp = await this.offer(); if (mine() && sdp) { this.line('ready', { library: 'browser' }); this.line('offer', { sdp }); } }
      catch { if (mine()) this.line('refused', { reason: 'other' }); }
      return;
    }
    if (v.dial != null && v.dial !== this.dial) return;
    if (l.op === 'answer') {
      const pc = this.pc;
      try { await pc?.setRemoteDescription({ type: 'answer', sdp: String(l.sdp ?? '') }); } catch { if (pc && pc === this.pc) this.line('lost', { cause: 'ice_failed' }); }
    } else if (l.op === 'reply') {
      if (l.mark === 'announced') { this.announced++; this.ended = false; this.cut(false); this.replyAt = performance.now(); }
      else if (l.mark === 'ended') { this.ended = true; this.replyAt = 0; setTimeout(() => { if (my === this.run) this.played(); }, 300); }
      // cut off by the person: what of the reply is still on its way is not heard, its words are read whole. (`abandoned` comes beside that mark and says
      // nothing more of the sound; one we do not know shuts nobody up)
      else { this.ended = false; this.replyAt = 0; if (l.mark === 'interrupted') { this.cut(true); this.whole(); } }
    } else if (l.op === 'mute') this.muteWord(l.muted === true);
    else if (l.op === 'hush' || l.op === 'close') this.hush();
  }

  /** A new connection, one sound both ways; its offer with the addresses this device has. */
  private async offer(): Promise<string | null> {
    // (another microphone may be on its way: the connection is made with that one — or without any, and is given it when it comes)
    const my = this.run; const dial = this.dial; await Promise.race([this.swap, new Promise((r) => setTimeout(r, SWAP_MS))]);
    // (meanwhile the engine may have asked for the next one, or the conversation may be over and another one going on)
    if (my !== this.run || dial !== this.dial) return null;
    this.hush(); const mic = this.mic?.getAudioTracks()[0]; if (!mic || !this.mic) return null;
    this.announced = 0; this.ended = false; this.replyAt = 0;
    const pc = this.pc = new RTCPeerConnection({ bundlePolicy: 'max-bundle' });
    const tr = pc.addTransceiver(mic.readyState === 'live' ? mic : 'audio', { direction: 'sendrecv', streams: [this.mic] });
    try { tr.setCodecPreferences(RTCRtpReceiver.getCapabilities('audio')!.codecs.filter((c) => /opus/i.test(c.mimeType))); } catch { /* an older browser: its own order */ }
    let broke: ReturnType<typeof setTimeout> | null = null;
    const lost = () => { if (pc === this.pc) this.line('lost', { cause: 'ice_failed' }); };
    pc.onconnectionstatechange = () => {
      if (broke) { clearTimeout(broke); broke = null; }
      if (pc.connectionState === 'connected') this.line('connected');
      else if (pc.connectionState === 'failed') lost();
      // from one network to another: a moment to find its way by itself, then a new connection
      else if (pc.connectionState === 'disconnected') broke = setTimeout(lost, 4000);
    };
    pc.ontrack = (e) => {
      const s = e.streams[0] ?? new MediaStream([e.track]);
      const a = this.speaker(); a.autoplay = true; this.cut(false); a.srcObject = s; this.play();
      this.ears.theirs = this.ear(s); this.last = null;
    };
    await pc.setLocalDescription(await pc.createOffer());
    if (pc.iceGatheringState !== 'complete') await new Promise<void>((r) => { const done = () => { if (pc.iceGatheringState === 'complete') r(); }; pc.addEventListener('icegatheringstatechange', done); setTimeout(r, 2500); });
    return pc === this.pc ? pc.localDescription?.sdp ?? null : null;
  }

  /** The reply has been heard to its end: until the engine is told, it takes the voice to be speaking still. */
  private played() { if (this.ended && !this.voiced) { this.ended = false; this.line('played_out', { announced: this.announced }); this.whole(); } }
  /** The loudspeaker is shut on what is left of a reply, or open again: with the next one, or by itself as soon as nothing more comes. */
  private cut(on: boolean) { this.cutAt = on ? performance.now() : 0; if (this.out) this.out.muted = on; }

  // ---- by which way the voice goes out (talkOut.ts) ----

  private speaker() { return (this.out ??= new Audio()); }
  private saved(): { id: string; by: string } | null { try { const v = JSON.parse(localStorage.getItem(WAY_KEY) ?? 'null'); return typeof v?.id === 'string' ? v : null; } catch { return null; } }
  /** The devices have names once the microphone is given: the ways there are, and the one to go by. */
  private async findWays(my: number) {
    let devs: MediaDeviceInfo[] = []; try { devs = await navigator.mediaDevices.enumerateDevices(); } catch { /* the browser's own way, then */ }
    if (my !== this.run) return;
    const had = new Set(this.ways.map((w) => w.id)); const saved = this.saved(); this.ways = waysOf(devs, typeof HTMLMediaElement.prototype.setSinkId === 'function');
    // (on a phone — the way it does go: the one chosen may have been refused, or gone)
    if (this.ways[0]?.by === 'mic') {
      this.way = wayNow(this.ways, this.heardBy);
      // … and it is taken again as soon as it is back
      if (saved?.by === 'mic' && saved.id && saved.id !== this.heardBy && had.size && !had.has(saved.id) && this.ways.some((w) => w.id === saved.id)) void this.relisten(my, () => this.heardBy !== saved.id);
      return;
    }
    this.way = wayNow(this.ways, saved?.id ?? null); await this.route();
  }
  private async route() {
    const a = this.speaker(); const id = this.way?.by === 'out' ? this.way.id : ''; if (typeof a.setSinkId !== 'function' || a.sinkId === id) return;
    // (it has gone meanwhile, or the browser does not give it: as the system has it)
    try { await a.setSinkId(id); } catch { this.way = this.ways.find((w) => w.id === '') ?? null; if (a.sinkId) await a.setSinkId('').catch(() => {}); }
  }
  /** The owner's word: this way, now and the next time. */
  async choose(w: Way) {
    try { localStorage.setItem(WAY_KEY, JSON.stringify({ id: w.id, by: w.by })); } catch { /* it holds for this conversation */ }
    if (w.by === 'out') { this.way = w; await this.route(); this.play(); return; }
    // (the conversation may have ended under the open menu: the choice is for the next one, and no microphone comes on)
    if (this.phase !== 'live') return;
    // (of several asked for one after another the last one is taken)
    await this.relisten(this.run, () => this.heardBy !== w.id && this.saved()?.id === w.id);
  }
  /** "Test the sound": two notes by the way the voice goes. */
  async ring() {
    const a = new Audio(URL.createObjectURL(chime())); const done = () => URL.revokeObjectURL(a.src); a.onended = done;
    try { const id = this.speaker().sinkId; if (id) await a.setSinkId(id); await a.play(); } catch (e) { done(); toast(e instanceof Error ? e.message : String(e), 'bad'); }
  }

  /** Every second: how much of the voice has come, by the connection's own count — whether it is heard then is the device's. */
  private async weigh(my: number) {
    const pc = this.pc; const now = performance.now(); const past = Math.min(60, (now - this.weighedAt) / 1000); this.weighedAt = now;
    // (nothing is to come of a reply that has ended or is cut off; a browser that waits for a touch does not even ask for the sound; and with the line to the
    // stand down nobody says that the reply is over)
    const speaks = this.status === 'speaking' && !this.ended && !this.cutAt && !this.deaf && !this.lost && this.greeted; if (this.status === 'speaking') this.sound.spoke += past;
    if (!pc || pc.connectionState !== 'connected') return;
    let r: { totalAudioEnergy?: number; totalSamplesDuration?: number } | undefined;
    try { (await pc.getStats()).forEach((x) => { if (x.type === 'inbound-rtp' && x.kind === 'audio') r = x; }); } catch { return; }
    if (my !== this.run || pc !== this.pc || r?.totalAudioEnergy === undefined || r.totalSamplesDuration === undefined) return;
    const was = this.last; this.last = { energy: r.totalAudioEnergy, secs: r.totalSamplesDuration }; if (!was) return;
    // (no second of sound has passed at all: nothing comes)
    const secs = r.totalSamplesDuration - was.secs; const came = secs > 0 && Math.sqrt(Math.max(0, r.totalAudioEnergy - was.energy) / secs) > HEARD;
    if (came) this.sound.came += past;
    if (came || !speaks) { this.sound.empty = 0; this.doubt = 0; this.hollow = false; return; }
    if (++this.sound.empty < HOLLOW_S) return;
    // the reply may be over and the server unable to say so — a network that went away without a word: it is asked, and what it had to say comes
    // before its answer
    if (!this.doubt) { this.doubt = Date.now(); this.send({ do: 'ping' }); return; }
    if (this.heardAt < this.doubt) return;
    this.sound.empty = 0; this.doubt = 0; if (this.sound.anew) { this.hollow = true; return; }
    this.sound.anew++; this.line('lost', { cause: 'ice_failed' });
  }
  /** One line for the journal of the service at the end of a conversation: how much of the voice came here, and by which way it went out. */
  private report() {
    const { spoke, came, anew, blocked, told } = this.sound; if (told || !this.since) return; this.sound.told = true;
    const w = this.way; const out = w && w.id === this.saved()?.id ? 'chosen' : w?.role === 'comms' ? 'comms' : 'system';
    this.send({ do: 'sound', spoke: Math.round(spoke), came: Math.round(came), out, anew, blocked, ...kinOf(navigator.userAgent, navigator.maxTouchPoints) });
  }

  // ---- the words of the voice in the feed ----

  /** A line of the voice has come as it is said — Claude Code gives it whole —: the feed shows it at the pace of the voice. */
  recite(ws: string, session: string, seq: number, text: string) {
    if (!this.is(ws, session) || this.phase !== 'live' || this.agentKind !== 'claude' || document.hidden || matchMedia('(prefers-reduced-motion: reduce)').matches) return;
    // (one that is not about to be said is there whole: it was cut off already, or heard to its end)
    if (!this.replyAt && this.status !== 'replying') return;
    this.tale = { text, at: performance.now(), from: 0 }; this.telling = { seq, shown: 0 };
  }
  private whole() { this.telling = null; this.tale = { text: '', at: 0, from: 0 }; }
  private tellOn(now: number) {
    const t = this.telling; if (!t) return; const { text, at } = this.tale;
    // (its line and the word that it is being said come by two ways, in either order; that of a long reply — seconds after its beginning: what has been
    // said by then is shown at once)
    if (!this.tale.from) { if (!this.replyAt && now - at < UNTOLD_MS) return; this.tale.from = this.replyAt || now; }
    const n = reached(text, Math.floor(LEAD + ((now - this.tale.from) / 1000) * PACE)); if (n >= text.length) { this.telling = null; return; }
    if (n > t.shown) this.telling = { seq: t.seq, shown: n };
  }

  private wave = new Float32Array(1024);
  private listen() {
    const loud = (a: AnalyserNode | null) => { if (!a) return 0; const b = this.wave; a.getFloatTimeDomainData(b); let s = 0; for (const x of b) s += x * x; return Math.sqrt(s / b.length); };
    const theirs = loud(this.ears.theirs); const now = performance.now();
    if (theirs > HEARD) { this.voiced = true; this.voicedAt = now; } else if (this.voiced && now - this.voicedAt > PAUSE_MS) { this.voiced = false; this.played(); }
    if (this.cutAt && (now - this.cutAt > CUT_MS || (now - this.cutAt > TAIL_MS && now - this.voicedAt > TAIL_MS))) this.cut(false);
    this.tellOn(now);
    const v = this.status === 'speaking' ? theirs : this.muted ? 0 : loud(this.ears.mine);
    this.level = Math.min(1, v * 7);
  }
}

export const talk = new Talk();

/** Whose conversation by voice the chat has that is not this page's: another device's. */
export const elsewhere = (info: SessionInfo | null | undefined) => { const c = info?.voice_call; return !!c && c.device !== DEVICE; };
