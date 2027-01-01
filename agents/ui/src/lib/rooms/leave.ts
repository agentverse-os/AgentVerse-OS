// What cuts work off in a room, and the question before it: a bot is taken out, the room begins anew, the room is deleted — in its panel, and in the room itself
// where it can only be read. The question names whose work goes — as it is while the question stands: a run of the schedule may begin under it —; where none does
// a bot goes without one, for he can be brought back.
import { tick } from 'svelte';
import { t } from '../i18n';
import { data } from '../state.svelte';
import { toast, toasts } from '../toast.svelte';
import { oneLine } from '../flowsLite';
import { rooms } from '../rooms.svelte';
import type { SessionInfo } from '../api';
import { askRoom, type Lines } from './ask';
import { editOf, edits, refused } from './edit.svelte';
import { hasFiles } from './files';
import { hasJobs } from './jobs.svelte';
import { roomSeen } from './host';
import type { OpenRoom } from './open.svelte';

/** The workers the bots have started in room `r`, by the bots' chats there */
export function workersOf(r: OpenRoom): { bot: string; s: SessionInfo }[] {
  const of = new Map(r.members.filter((m) => m.chat).map((m) => [m.chat, m.id]));
  return (data.project(r.shown?.workspace ?? '')?.sessions ?? []).flatMap((s) => { const bot = s.bot?.kind === 'worker' ? of.get(s.bot.by ?? '') : undefined; return bot ? [{ bot, s }] : []; });
}
/** Whose work is cut off, of all or of bot `id` alone: the bots who have something not over, and the workers; '' — nobody's. One who is at work apart is spoken for by his worker; where none is seen at work — helpers of his own, a worker
 *  who goes on when his limit is over — by his name */
function cutOff(r: OpenRoom, id = ''): string {
  const of = (bot: string) => !id || bot === id, hands = workersOf(r).filter(({ bot, s }) => of(bot) && (['starting', 'working', 'waiting'].includes(s.status) || (s.pending ?? 0) > 0));
  const bots = r.turns.filter((x) => of(x.bot) && (x.state !== 'apart' || !hands.some((h) => h.bot === x.bot))).map((x) => r.bot(x.bot).name);
  return [...bots, ...hands.map(({ s }) => t('rm.m.worker', { task: oneLine((s.bot as { task?: string } | null)?.task || s.title, 60) }))].join(', ');
}
/** Whose chats have something running that no answer waits for — a server he was asked to raise —, of all who were ever here: it goes with the chat, and nothing on the screen says that it is there. (Helpers are his work: `cutOff`) */
function running(r: OpenRoom): string {
  const all = data.project(r.shown?.workspace ?? '')?.sessions ?? [];
  return r.members.filter((m) => { const s = m.chat ? all.find((x) => x.id === m.chat) : undefined; return !!s?.alive && (s.tasks ? s.tasks.some((x) => x.task_type !== 'local_agent') : (s.background ?? 0) > 0); }).map((m) => m.name).join(', ');
}
/** The yellow lines of a question behind which the chats are gone */
function goes(r: OpenRoom, busy: string): Lines { const left = running(r); return [...(busy ? [{ warn: busy }] : []), ...(left ? [{ warn: t('rm.q.left', { who: left }) }] : [])]; }

/** what says that a bot is out, with "Bring back": it goes when he is back, whichever way */
const told = new Map<string, number>();
/** Bot `id` comes in, or comes back; `leads` — he led when he went */
export async function bringIn(r: OpenRoom, id: string, leads = false): Promise<void> {
  const key = `${r.id}:${id}`; toasts.drop(told.get(key) ?? -1); told.delete(key); const no = await r.change({ add: id, ...(leads ? { lead: id } : {}) }); if (no) refused(r, no);
}
/** Bot `id` goes: at once while he is quiet, after the question while he is at work. He keeps his chat, so "Bring back" stands at the bottom for nine seconds; one
who led leads again by it */
export async function takeOut(r: OpenRoom, id: string): Promise<void> {
  const room = r.shown; if (!room?.bots.includes(id)) return;
  const bot = r.bot(id).name, led = room.lead === id, next = room.bots.find((x) => x !== id) ?? '', who = () => cutOff(r, id), go = () => r.change({ out: id });
  if (who()) { if (!(await askRoom({ title: t('rm.q.out', { bot }), lines: () => [...(who() ? [{ warn: t('rm.q.busy', { who: who() }) }] : []), `${led ? `${t('rm.q.lead', { lead: r.bot(next).name })} ` : ''}${t('rm.q.back')}`], yes: t('rm.q.outYes'), go }))) return; }
  else { const no = await go(); if (no) return refused(r, no); }
  // (he has gone to another room meanwhile: `offScreen`)
  if (r.gone || !roomSeen(r.id)) return; const lead = led ? r.shown?.lead ?? '' : '';
  told.set(`${r.id}:${id}`, toast(lead ? t('rm.o.outLead', { bot, lead: r.bot(lead).name }) : t('rm.n.out', { bot }), 'info', { label: t('rm.o.back'), run: () => void bringIn(r, id, led) }));
}
/** Room `r` goes off the screen: "Bring back" goes with it — in another room it would say what is not so there, and change what he does not see; he stands in "Add a bot" —, anything else that pops up of it names it */
export function offScreen(r: OpenRoom): void { for (const [k, id] of told) if (k.startsWith(`${r.id}:`)) { toasts.drop(id); told.delete(k); } void tick().then(() => editOf(r).away()); }
/** "Start over" is asked always: it cannot be brought back. True — the room has begun anew */
export function askAnew(r: OpenRoom): Promise<boolean> {
  const keep = hasJobs() ? (hasFiles() ? 'rm.q.anewKeepAll' : 'rm.q.anewKeepJobs') : hasFiles() ? 'rm.q.anewKeepFiles' : 'rm.q.anewKeep';
  // (a message whose files are on their way comes behind the divider, to bots who know nothing of what it speaks of)
  const waits = () => r.unsent.some((u) => u.state !== 'dropped');
  return askRoom({ title: t('rm.q.anew'), lines: () => { const who = cutOff(r); return [t('rm.q.anewLose'), t(keep), ...goes(r, who && t('rm.q.busy', { who })), ...(waits() ? [{ warn: t('rm.q.anewUnsent') }] : [])]; }, yes: t('rm.m.anew'), go: () => r.beginAnew() });
}

/** What goes with the room and what stays: the title and the lines. The schedule and the files are named once their part is there */
function question(room: string): { title: string; lines: string[] } {
  const jobs = hasJobs(), files = hasFiles(); if (jobs || files) return { title: t('rm.q.del', { room }), lines: [t(!files ? 'rm.q.delJobs' : jobs ? 'rm.q.delAll' : 'rm.q.delFiles'), t(files ? 'rm.q.delRest' : 'rm.q.delKeep')] };
  // (neither: the older words, whose first sentence is the title)
  return { title: t('rm.q.del', { room }), lines: [`${t('rm.m.deleteAsk', { room: '\u0001' }).replace(/^[^\u0001]*\u0001[^?]*\?\s*/, '')}.`] };
}
let going = false;
/** Asked, then deleted; false — he has said no, or it did not go: why is said */
export async function askRemove(r: OpenRoom): Promise<boolean> {
  const room = r.shown?.name ?? '', busy = () => { const who = cutOff(r); return who && t('rm.m.deleteBusy', { who }); };
  if (edits()) { const q = question(room); if (!(await askRoom({ title: q.title, lines: () => [...q.lines, ...goes(r, busy() && `${busy()}.`)], yes: t('rm.q.delYes'), bad: true, go: () => r.remove() }))) return false; }
  else {
    const q = question(room), ask = hasJobs() || hasFiles() ? [q.title, ...q.lines, busy()].filter(Boolean).join(' ') : [t('rm.m.deleteAsk', { room }), busy()].filter(Boolean).join('. '); if (going || !window.confirm(ask)) return false;
    going = true; const no = await r.remove(); going = false; if (no) { toast(no, 'bad'); return false; }
  }
  toast(t('rm.m.deleted'), 'info'); void rooms.read(); return true;
}
