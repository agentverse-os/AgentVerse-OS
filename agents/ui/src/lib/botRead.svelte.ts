// What the views of one bot read and keep: "bot context" (botContext.ts) for the conversation the views are about, and what the owner
// has under his hands in them — the three texts as typed, what is open or folded, what is being answered. "Work" and "Memory" stand
// side by side on a wide screen, and a view moves between the main area and a panel as the window changes: both read this one object,
// so one read serves both, the refresh, the retry after an error and the read after the owner's "Pause" reach both, and a view that
// moves keeps what was typed and opened in it. One per bot shown (Bots.svelte): another bot starts empty, as the panel did. Reads go
// through the app's one reader (state.svelte.ts `botContextOf`): where the bot's workers stand comes with them.
import { data, msg } from './state.svelte';
import { isText, type PanelContext, type SourceKey, type TextKey, type DiaryLine } from './botContext';

export class BotRead {
  readonly id: string;
  /** the conversation last asked for (null — the common chat): the half-minute's read and a read after an action are about it */
  thread: string | null = null;
  cx = $state<PanelContext | null>(null);
  loaded = $state(false);
  loadErr = $state('');
  loading = $state(false);
  /** the three texts as typed (`base` — as the adapter has them) */
  text = $state<Record<TextKey, string>>({ soul: '', owner: '', memory: '' });
  base = $state<Record<TextKey, string>>({ soul: '', owner: '', memory: '' });
  saving = $state<'' | TextKey>('');
  saveErr = $state<Partial<Record<TextKey, string>>>({});
  /** a proposal or the sleep being answered */
  busy = $state('');
  convBusy = $state(false);
  convErr = $state('');
  decideErr = $state<{ id: string; text: string } | null>(null);
  sleepErr = $state('');
  sleepDiff = $state(false);
  // ---- what is open. On a phone the view-only blocks start folded to one line: the view is long enough with the texts
  open = $state({ map: true, whole: false, chronicle: false });
  openSrc = $state<Record<SourceKey, boolean>>({ identity: true, soul: true, owner: true, memory: true, rules: true, abilities: true, project: true, servers: true, diary: false, conversations: true, items: true, recap: true, rooms: true, voice: false });
  openHist = $state<Record<TextKey, boolean>>({ soul: false, owner: false, memory: false });
  openText = $state<Record<string, boolean>>({});
  openDay = $state<Record<string, boolean>>({});
  dayLines = $state<Record<string, DiaryLine[]>>({});
  older = $state<DiaryLine[]>([]);
  olderDays = $state<string[] | null>(null);
  olderLoading = $state(false);
  private seq = 0;
  constructor(id: string, phone: boolean) {
    this.id = id;
    if (phone) for (const k of ['identity', 'rules', 'abilities', 'project', 'servers', 'conversations', 'items', 'recap', 'rooms'] as SourceKey[]) this.openSrc[k] = false;
  }
  dirtyOf(k: TextKey) { return this.text[k] !== this.base[k]; }
  get anyDirty() { return this.text.soul !== this.base.soul || this.text.owner !== this.base.owner || this.text.memory !== this.base.memory; }
  /** Read the context for `thread`. Another conversation of the same bot does not empty the views: the texts being typed are the
   *  bot's, the same in every conversation, and what was read for the one shown before stays, under its name, until the answer comes.
   *  `quiet` — no "loading…"; `fresh` — after the owner's own action: a read begun after it, not one on its way (that one has the
   *  context of before it) */
  async load(thread: string | null = this.thread, quiet = false, fresh = false) {
    this.thread = thread;
    const n = ++this.seq; if (!quiet) this.loading = true;
    try {
      const c = await data.botContextOf(this.id, thread, fresh); if (n !== this.seq) return;
      this.cx = c;
      // a text the owner is editing is not replaced; the others follow what the bot wrote
      for (const s of c.sources) if (isText(s.key)) { const v = s.text ?? ''; if (!this.dirtyOf(s.key) || !this.loaded) this.text[s.key] = v; this.base[s.key] = v; }
      this.loaded = true; this.loadErr = '';
    } catch (e) { if (n === this.seq) this.loadErr = msg(e); }
    finally { if (n === this.seq) this.loading = false; }
  }
  /** the half-minute's read while a view reads: not while anything is being typed, saved or answered */
  tick() { if (!this.anyDirty && !this.saving && !this.busy && !this.convBusy) void this.load(this.thread, true); }
}
