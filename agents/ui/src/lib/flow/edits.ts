// The scheme with the owner's edits on top of what the service has: undo, redo, saving with `rev`, another device, no connection.
// No runes and no network: `io` brings both (open.svelte.ts), so node drives it.
import { applyAll, type Graph, type Lost, type Op } from './graph';

export interface Fields { name?: string; dir?: string; enabled?: boolean; limit_run_usd?: number; limit_day_usd?: number }
export interface Base { rev: number; graph: Graph | null }
export type Saving = 'saved' | 'wait' | 'sending' | 'away' | 'refused';
export interface Io {
  put(body: { rev: number; graph?: Graph } & Fields): Promise<{ rev: number }>;   // throws an Error with `status`, `why`, `body` (api.ts `own`)
  get(): Promise<Base>;
  after(ms: number, f: () => void): () => void;
  /** `was`: the scheme before, for the names */
  lost(l: Lost[], was: Graph): void; changed(): void;
}
/** what the service has not said yes to, as it is written down on the device: `rev` — of the scheme it was made on */
export interface Unsent { rev: number; ops: Op[]; fields: Fields }
interface Act { ops: Op[]; tag: string }
const HOLD = 400, RETRY = [2000, 5000, 15000, 30000], DEPTH = 100;

export class Edits {
  graph: Graph; fields: Fields = {}; saving: Saving = 'saved'; error = ''; gone = false;
  done: Act[] = []; undone: Act[] = [];                    // what takes the last act back, what brings it again
  private base: Base; private mine: Act[] = [];            // what the service has as far as is known; what it has not said yes to
  private sent = 0; private busy = false; private flight: Promise<void> | null = null; private heard = 0; private tries = 0; private clashes = 0; private timer: (() => void) | null = null; private io: Io;
  constructor(base: Base, io: Io) { this.base = base; this.graph = base.graph!; this.io = io; }
  get rev() { return this.base.rev; }
  get unsent() { return this.mine.length > 0 || Object.keys(this.fields).length > 0; }
  get pending(): Unsent | null { return this.unsent ? { rev: this.base.rev, ops: this.mine.flatMap((a) => a.ops), fields: this.fields } : null; }

  /** An act of the owner: one step of undo. The same `tag` as the last one's (typing in one field, a card pushed by the arrow keys) goes on with that step. */
  edit(ops: Op[], tag = ''): boolean {
    const r = applyAll(this.graph, ops); if (r.graph === this.graph) return false;
    this.graph = r.graph; this.undone = []; const last = this.done.at(-1), m = this.mine.at(-1);
    if (tag && last?.tag === tag) { const b = last.ops[0], n = ops[0]; if (b.op === 'set' && n.op === 'set') last.ops = [{ ...b, was: n.value }]; } else this.done = [...this.done, { ops: r.back, tag }].slice(-DEPTH);
    if (tag && m?.tag === tag && this.mine.length > this.sent) m.ops = ops; else this.mine.push({ ops, tag });
    this.plan(HOLD); return true;
  }
  /** The field is left, the key is up, the card is let go. */
  seal() { for (const a of [this.done.at(-1), this.mine.at(-1)]) if (a) a.tag = ''; }
  undo() { return this.turn(this.done, this.undone); }
  redo() { return this.turn(this.undone, this.done); }
  /** false: nothing changed — another device has written there since. */
  private turn(from: Act[], to: Act[]): boolean {
    const a = from.pop(); if (!a) return false; const r = applyAll(this.graph, a.ops); if (r.graph === this.graph) { this.io.changed(); return false; }
    this.graph = r.graph; to.push({ ops: r.back, tag: '' }); this.mine.push({ ops: a.ops, tag: '' }); this.plan(HOLD); return true;
  }
  /** Fields of the workflow itself: saved the same way, no step of undo. */
  patch(f: Fields) { this.fields = { ...this.fields, ...f }; this.plan(HOLD); }

  private plan(ms: number) { this.timer?.(); this.saving = this.busy ? 'sending' : 'wait'; this.timer = this.io.after(ms, () => { this.timer = null; void this.save(); }); this.io.changed(); }
  /** Sends what is not saved now: the page is hidden, the connection is back, "retry". */
  save(): Promise<void> { return this.flight ??= this.send().finally(() => { this.flight = null; }); }
  /** Before a start: true when everything is saved. */
  async flush(): Promise<boolean> { for (let i = 0; i < 8 && this.unsent && !this.gone; i++) { await this.save(); if (this.saving === 'away' || this.saving === 'refused') return false; } return !this.unsent && !this.gone; }
  private async send(): Promise<void> {
    if (this.gone) return; this.timer?.(); this.timer = null; if (!this.unsent) { this.saving = 'saved'; this.io.changed(); return; }
    this.busy = true; this.saving = 'sending'; this.sent = this.mine.length; this.io.changed(); const graph = this.graph, fields = this.fields, whole = this.sent > 0;
    try {
      const row = await this.io.put({ rev: this.base.rev, ...(whole ? { graph } : {}), ...fields });
      this.base = { rev: row.rev, graph: whole ? graph : this.base.graph }; this.mine = this.mine.slice(this.sent);
      this.fields = Object.fromEntries(Object.entries(this.fields).filter(([k, v]) => fields[k as keyof Fields] !== v)); this.tries = this.clashes = 0; this.error = ''; this.busy = false; this.sent = 0;
      if (this.unsent) this.plan(this.timer ? HOLD : 0); else { this.saving = 'saved'; this.io.changed(); }
      if (this.heard > this.base.rev) void this.read();
    } catch (e) {
      const r = e as Error & { status?: number; why?: string; body?: { flow?: Base } }; this.busy = false; this.sent = 0;
      if (r.status === 409 && r.why === 'rev' && r.body?.flow) { this.take(r.body.flow, true); if (this.unsent) this.plan(++this.clashes > 5 ? RETRY[0] : 0); else { this.saving = 'saved'; this.io.changed(); } }
      else if (r.status === 404) { this.gone = true; this.io.changed(); }
      else if (r.status && r.status < 500) { this.saving = 'refused'; this.error = r.message; this.io.changed(); }
      else { this.plan(RETRY[Math.min(this.tries++, RETRY.length - 1)]); this.saving = 'away'; this.error = r.message; this.io.changed(); }
    }
  }
  /** The hub said the workflow has this `rev`; 0: it is gone. */
  frame(rev: number) { if (rev === 0) { this.gone = true; this.io.changed(); return; } this.heard = Math.max(this.heard, rev); if (!this.busy && rev > this.base.rev) void this.read(); }
  private async read() { try { this.take(await this.io.get()); } catch { /* the next frame, the next minute */ } }
  /** What the service has now, with the owner's unsent edits on top. An answer no newer than what is known, or one that comes while a save is on its way, is passed
   *  by; the one of a refused save (`sure`) is taken whatever its number: after a backup was put back the service's is the lower one. */
  take(f: Base, sure = false) {
    if (this.busy || !f.graph || (!sure && f.rev <= this.base.rev)) return; const was = this.graph; this.base = f;
    const r = applyAll(f.graph, this.mine.flatMap((a) => a.ops)); this.graph = r.graph; if (r.lost.length) this.io.lost(r.lost, was); this.io.changed();
  }
}
