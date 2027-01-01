import { forgetting } from './ownerData';
import { t } from './i18n';
import { chatField, keepChatField, type ChatFile, type Pressed } from './uploads';
import type { NoRoom } from './roomsLite';

export type DraftImage = { name: string; type: string; data: string; url: string };
/** A file of any kind in the field (chatFiles.svelte.ts). `no` — the host has not taken it: why, and what would make room for it there */
export type FieldFile = Omit<ChatFile, 'data' | 'url'> & { no: { words: string; room: NoRoom | null } | null };
/** A message with files that was sent by the press and waits for them. It says what it said then: its words stand over the field, which is his again — what he types or says meanwhile is `Draft.next` —, and once anything of it is another it is called
 *  back. `how` — what it waits for now */
export type Waiting = Omit<Pressed, 'next' | 'edit'> & { images: DraftImage[]; files: string[]; edit: { seq: number } | null; how: 'files' | 'offline' | 'behind' | 'laying' | 'stands' | 'starts' | 'silent' | 'going' };
/** The request_id of the draft's message through the host's inbox of a bot's conversation: `sig` — the draft it is of (`draftSig`: its
 *  text and its pictures), `rid` — the id its message goes under, `unsure` — a request went under it and its answer did not come (the
 *  connection broke, the service failed, the page was put away meanwhile). The same draft sent again goes under the same id — the
 *  service gives back the same record, nothing is written twice. It lives and ends with the draft: in memory with it (a visit to
 *  another conversation), in localStorage beside its text (a reload, a tab the phone put away); a draft that is another message now —
 *  its text edited or cleared, a picture added or taken out — ends it, and so does every answer of the service that is sure: the
 *  message recorded, refused, or recorded before */
export type Resend = { sig: string; rid: string; unsure: boolean };
export type Draft = {
  text: string; images: DraftImage[]; files: FieldFile[]; waits: Waiting | null; error: string; editing: { seq: number } | null;
  beforeEdit: { text: string; images: DraftImage[]; files: FieldFile[] } | null;
  sending: boolean; readingImages: number; /** typed or said while a message waits (`waits`): the field shows it then */ next: string;
  permissionPending: Record<string, boolean>; permissionSent: Record<string, boolean>; permissionErrors: Record<string, string>;
  resend: Resend | null;
};
/** A draft as a signature: its pictures by kind, length and ends (the content itself is megabytes), its files by their numbers, its text without the blanks around it */
export const draftSig = (text: string, images: readonly Pick<DraftImage, 'type' | 'data'>[], files: readonly string[] = []): string => [...files.map(f => `file:${f}`), ...images.map(im => `img:${im.type}:${im.data.length}:${im.data.slice(0, 48)}:${im.data.slice(-48)}`), `txt:${text.trim()}`].join('\n');
/** (`#` stands in no id of a workspace or of a conversation: no draft's text has this key) */
const ridKey = (key: string) => `${key}#rid`;
/** What the storage keeps of it: a request_id found there is one whose answer never came — the page went away first */
function storedResend(key: string): Resend | null {
  try {
    const r = JSON.parse(localStorage.getItem(ridKey(key)) ?? 'null') as Partial<Resend> | null;
    return r && typeof r.sig === 'string' && typeof r.rid === 'string' && /^[A-Za-z0-9._:-]{1,120}$/.test(r.rid) ? { sig: r.sig, rid: r.rid, unsure: true } : null;
  } catch { return null; }
}
// Pictures stay in memory when the view unmounts; only text goes to localStorage — and the files beside it, whose bytes the browser keeps
// (uploads.ts): a message that was pressed and had not gone waits again, or stands in the field as it was. Pending sends and file reads use the same
// object after navigation.
const drafts = new Map<string, Draft>();
export function codeDraft(key: string): Draft {
  const existing = drafts.get(key); if (existing) return existing;
  let text = ''; try { text = localStorage.getItem(key) ?? ''; } catch {}
  // (one that had pictures in itself has them in the page it was pressed in alone: without that it does not go — chatFiles.svelte.ts `moves`)
  const kept = chatField(key), p = kept.pressed, files = kept.files.map(inField), waits: Waiting | null = p && files.length && !p.edit ? { text: p.text, pictures: p.pictures, skills: p.skills, images: [], files: files.map((f) => f.file), edit: null, how: 'files' } : null;
  // (an edit is not taken up again: what is behind the message may be another by now. It is said, or the next press would send it as a new message unasked)
  const draft = $state<Draft>({ text: waits ? p!.text : behind(p?.text ?? text, p?.next ?? ''), next: waits ? p!.next : '', images: [], files, waits, error: p?.edit ? t('cf.editLost') : '', editing: null, beforeEdit: null, sending: false, readingImages: 0, permissionPending: {}, permissionSent: {}, permissionErrors: {}, resend: storedResend(key) });
  // Persist accepted sends even when their original component has already unmounted.
  $effect.root(() => {
    $effect(() => {
      const value = draft.text;
      try { if (forgetting()) return; if (value.trim()) localStorage.setItem(key, value); else localStorage.removeItem(key); } catch {}
    });
    // the request_id of the draft's message is kept beside its text…
    $effect(() => {
      const r = draft.resend;
      try { if (forgetting()) return; if (r) localStorage.setItem(ridKey(key), JSON.stringify({ sig: r.sig, rid: r.rid })); else localStorage.removeItem(ridKey(key)); } catch {}
    });
    // …and the files that stand in the field, and that the message was pressed
    $effect(() => { keepFiles(key, draft); });
    // (a message that waits is what stood in the field at the press: once anything of it is another — a file was taken off, a picture —, it waits no more)
    $effect(() => { const w = draft.waits; if (w && w.how !== 'going' && !sameAs(draft, w)) letGo(draft); });
    // …and the request_id ends once the draft is another message (one kept over a reload whose pictures the reload lost, too)
    $effect(() => { const sig = draftSig(draft.text, draft.images, draft.files.map(f => f.file)); const r = draft.resend; if (r && r.sig !== sig) draft.resend = null; });
  });
  drafts.set(key, draft); return draft;
}
export const inField = ({ data: _d, url: _u, ...f }: ChatFile): FieldFile => ({ ...f, no: null });
export const sameAs = (d: Draft, w: Waiting): boolean => d.text === w.text && (d.editing?.seq ?? 0) === (w.edit?.seq ?? 0) && d.images.length === w.images.length && d.files.length === w.files.length && d.files.every((f, i) => f.file === w.files[i]);
/** The field as the device keeps it */
export function keepFiles(key: string, d: Draft): void {
  const w = d.waits; keepChatField(key, d.files.map((f) => ({ ...f, data: '', url: '' })), w ? { text: w.text, pictures: w.pictures, skills: w.skills && { ...w.skills }, next: d.next, edit: !!w.edit } : null);
}
const behind = (words: string, said: string): string => (!said ? words : words.trim() ? `${words.trimEnd()}\n${said}` : said);
/** The message waits no more: it has gone, or stands in the field again. What was typed or said meanwhile is there too, behind its words */
export function letGo(d: Draft): void { const said = d.next; if (said) d.text = behind(d.text, said); d.next = ''; d.waits = null; }
/** the drafts of this page, by their keys */
export const openDrafts = (): Iterable<[string, Draft]> => drafts;
/** What was sent leaves the field, and nothing that was put in meanwhile; behind an edit the draft it had put aside is back. The files that are no more in it */
export function takeOut(d: Draft, m: { text: string; images: readonly DraftImage[]; files: readonly string[]; edit: { seq: number } | null }): FieldFile[] {
  const gone = d.files.filter((f) => m.files.includes(f.file));
  if (d.text === m.text) d.text = '';
  d.images = d.images.filter((im) => !m.images.includes(im)); d.files = d.files.filter((f) => !m.files.includes(f.file));
  if (m.edit && d.editing === m.edit) { d.editing = null; if (!d.text) d.text = d.beforeEdit?.text ?? ''; d.images = [...(d.beforeEdit?.images ?? []), ...d.images]; d.files = [...(d.beforeEdit?.files ?? []), ...d.files]; d.beforeEdit = null; }
  return gone;
}
