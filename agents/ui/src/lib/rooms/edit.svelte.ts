// "Room": who is here, the name, the instructions for all, "Start over". What the view of a room and its panel ask of it, and what he is changing there and has
// not saved.
import { tick } from 'svelte';
import { t } from '../i18n';
import { data, ui } from '../state.svelte';
import { toast, toasts, type Toast, type ToastAction } from '../toast.svelte';
import { oneLine } from '../flowsLite';
import { ROOM_SIZE } from '../roomsLite';
import { roomSeen } from './host';
import { keep, keptOf, type Typed } from './kept';
import type { OpenRoom } from './open.svelte';

/** the service has this part: nothing of it is drawn before */
export const edits = (): boolean => data.knows('room_edit') === true;
/** What the panel at the side is called, and the presses on the head that open it: with this part there is more in it than who is here */
export const panelTitle = (): string => t(edits() ? 'rm.m.title' : 'rm.members');
/** a refusal nothing on the screen has a place for (a room that is gone has said so itself) */
export const refused = (r: OpenRoom, no: string): void => { if (!r.gone) toast(called(r, no), 'bad'); };
/** What pops up of a room says of which one it is once he is elsewhere */
function called(r: OpenRoom, words: string): string { const name = `${r.shown?.name ?? ''}: `; return roomSeen(r.id) || words.startsWith(name) ? words : `${name}${words[0].toLowerCase()}${words.slice(1)}`; }

/** What stands in the two fields of the panel. It is the room's, not the panel's: a Fold is turned, the panel stands beside the chat or over it, and the field is open in it still. The instructions he has typed outlive the panel and a
 *  reload of the app (kept.ts); a name does not: that it is not saved is said while it can be */
class Edit {
  /** the field of the name is open, with this in it; why it was refused */
  naming = $state(false); name = $state(''); nameNo = $state('');
  /** the field of the instructions is open; what he has typed in it, null — nothing: it shows what the room has; why it was refused */
  open = $state(false); typed = $state.raw<Typed | null>(null); no = $state('');
  saving = $state(false); #on = 0; #going: Promise<void> | null = null;
  /** what pops up: about the instructions, and of that — that they are not saved, that what he typed was put away; about the name */
  #said = -1; #owed = -1; #dropped = -1; #named = -1;
  /** the list to add a bot from is to open: a room nobody is in leads there */
  adds = $state(false);
  constructor(private readonly r: OpenRoom) { this.typed = keptOf(r.id).about; }
  /** What pops up about the instructions stands alone: "not saved" says no more what is so once they are, and a former "Back to the former ones" would bring back
  something else */
  #say(words: string, kind: Toast['kind'] = 'ok', action?: ToastAction) { toasts.drop(this.#said); this.#said = toast(called(this.r, words), kind, action); }
  /** The room is off the screen: what still stands there about it names it */
  away(): void {
    if (this.r.gone) return; const named = (id: number): number => { const x = toasts.list.find((y) => y.id === id), words = x ? called(this.r, x.text) : ''; if (!x || words === x.text) return id; toasts.drop(id); return toast(words, x.kind, x.action); };
    const was = this.#said; this.#said = named(was); if (this.#owed === was) this.#owed = this.#said; if (this.#dropped === was) this.#dropped = this.#said; this.#named = named(this.#named);
  }
  get text(): string { return this.typed?.text ?? this.r.told; }
  /** he has typed what the room does not have, and it is not on its way */
  get unsaved(): boolean { return !!this.typed && !this.saving && this.typed.text.trim() !== this.r.about; }
  /** the room has other instructions by now than those he began from: they stand beside his */
  get other(): boolean { return this.unsaved && this.typed!.at !== this.r.about_at; }
  /** so many characters too many */
  get over(): number { return Math.max(0, [...this.text.trim()].length - ROOM_SIZE.about); }
  get nameOver(): number { return Math.max(0, [...this.name.replace(/\s+/g, ' ').trim()].length - ROOM_SIZE.name); }
  /** The panel is on the screen. Returns the way out: gone for good — not moved —, and what was typed is not saved: that is said, with a way to save it */
  mount(): () => void { this.#on++; return () => { this.#on--; void tick().then(() => { if (!this.#on) this.#left(); }); }; }
  #left() {
    if (this.naming) { this.naming = false; const name = oneLine(this.name); if (name && name !== this.r.shown?.name && !this.r.gone) this.#noName(); }
    if (!this.open) return; this.open = false; if (this.unsaved && !this.r.gone) this.#owe();
  }
  /** (`no` — it was refused with the panel shut: why, and the way there where he has to compare; else another try) */
  #owe(no = ''): void { this.#say(no ? `${t('rm.o.unsaved')}: ${no}` : t('rm.o.unsaved'), no ? 'bad' : 'info', no && this.other ? { label: t('rm.o.look'), run: () => this.#there() } : { label: t('common.save'), run: () => void this.save() }); this.#owed = this.#said; }
  #noName(no = ''): void { toasts.drop(this.#named); this.#named = toast(called(this.r, no ? `${t('rm.o.nameUnsaved')}: ${no}` : t('rm.o.nameUnsaved')), no ? 'bad' : 'info', { label: t('common.save'), run: () => void this.saveName() }); }
  #there(): void { ui.openRoom(this.r.id, { page: 'members' }); }

  rename(): void { this.name = this.r.shown?.name ?? ''; this.nameNo = ''; this.naming = true; }
  async saveName(): Promise<void> {
    const name = oneLine(this.name); if (!name) return; if (this.nameOver) { this.naming = true; if (!this.#on) this.#there(); return; } this.naming = false; if (name === this.r.shown?.name) return;
    const no = await this.r.change({ name }); if (!no || this.r.gone) return; if (!this.#on) return this.#noName(no);
    // (he may have begun to type another one meanwhile)
    if (!this.naming) this.name = name; this.nameNo = no; this.naming = true;
  }

  /** (what was typed and is by now what the room has — saved on another device — is nothing typed) */
  begin(): void { if (this.typed && !this.saving && !this.unsaved) this.#set(null); this.no = ''; this.open = true; toasts.drop(this.#owed); }
  type(text: string): void { this.no = ''; toasts.drop(this.#dropped); this.#set({ text, at: this.typed?.at ?? this.r.about_at }); }
  /** "Cancel" stands beside "Save", Escape under any finger: what he had typed can be had back for a moment, until he types something else */
  cancel(): void { const x = this.unsaved ? this.typed : null; this.no = ''; this.open = false; this.#set(null); if (!x) return; this.#say(t('rm.o.dropped'), 'info', { label: t('rm.o.back'), run: () => { this.#set(x); this.open = true; if (!this.#on) this.#there(); } }); this.#dropped = this.#said; }
  #set(v: Typed | null) { this.typed = v; keep(this.r.id, { about: this.unsaved ? v : null }); }
  /** (saved, opened again and saved once more while the first is on its way: it goes behind that one) */
  async save(): Promise<void> { if (this.#going) { this.open = false; await this.#going; if (!this.typed) return; } const p = (this.#going = this.#save()); await p; if (this.#going === p) this.#going = null; }
  /** By the version he has seen: the one he began from, or the one that stands beside his text now. Another one by then — nothing is written over, both stand side by side */
  async #save(): Promise<void> {
    const x = this.typed, text = x?.text.trim() ?? '', former = this.r.about; if (!x || text === former) return this.cancel();
    if (this.over) { this.open = true; if (!this.#on) this.#there(); return; } const at = this.open && this.other ? this.r.about_at : x.at; this.open = false; this.no = ''; this.saving = true;
    const no = await this.r.change({ about: text, about_at: at }); this.saving = false; if (this.r.gone) return; if (no) return this.#no(no);
    // (what he has typed while it was on its way is begun from it)
    const now = this.r.about_at; this.#set(this.typed === x ? null : this.typed && { ...this.typed, at: now });
    this.#say(t(text ? 'rm.o.saved' : 'rm.o.cleared'), 'ok', former ? { label: t('rm.o.former'), run: () => void this.r.change({ about: former, about_at: now }).then((no) => (no ? refused(this.r, no) : this.#say(t('rm.o.saved')))) } : undefined);
  }
  /** (the panel is shut: it opens at the field the next time) */
  #no(no: string) { this.no = no; this.open = true; if (!this.#on) this.#owe(no); }
}
const all = new WeakMap<OpenRoom, Edit>();
export const editOf = (r: OpenRoom): Edit => { let e = all.get(r); if (!e) all.set(r, (e = new Edit(r))); return e; };

/** A field in the panel with its buttons under it: all of it stays in sight when a phone brings its keyboard up, and while what is typed grows */
export function inSight(form: HTMLElement) {
  const look = () => form.scrollIntoView({ block: 'nearest' }), ro = new ResizeObserver(look), body = form.closest('.rs-body'); if (body) ro.observe(body); ro.observe(form); return { destroy: () => ro.disconnect() };
}
