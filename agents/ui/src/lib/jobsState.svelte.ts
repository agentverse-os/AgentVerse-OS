// The jobs of the bots the app holds: a bot's list while "Work" shows the bot, the runs of a job while its card is open — read when shown,
// again at the hub's word of the bot's jobs (`bot_jobs`: a job or a run of the bot changed) and when the hub's socket came back (what the hub
// said meanwhile is lost). No timer. One read of a list (or of runs) at a time: what asks meanwhile reads once more after it. The owner's clock
// for the preview of a schedule: the zone's table of offsets the service sends with the routines.
import { agents, plainId } from './api';
import { hubTaps, msg } from './state.svelte';
import { jobsApi, listOf, runsOf, type JobsList, type JobRun } from './botJobs';
import { t } from './i18n';

export type Slot<T> = { value: T | null; err: string; loading: boolean; at: number };

class JobsState {
  /** by bot */
  lists = $state<Record<string, Slot<JobsList>>>({});
  /** by `bot#job` (`runsKey`: a bot's id may have a colon — api.ts `plainId` —, never a `#`) */
  runs = $state<Record<string, Slot<JobRun[]>>>({});
  /** the owner's zone as the service's routines say it: `offsets` — `[from unix, minutes ahead of UTC]` (logic.svelte.ts `cron`) */
  zone = $state<{ offsets: [number, number][]; name: string | null } | null>(null);
  private views = new Map<string, number>();
  private busy = new Set<string>(); private again = new Set<string>();
  private zoneAt = 0; private zoneBusy = false;

  /** "Work" shows bot `id`: its list read now and again at the hub's word while it does; the function returned — it does not any more */
  watch(id: string): () => void { return this.hold(id); }
  /** the card of job `job` of bot `id` is open: its runs, the same way */
  watchRuns(id: string, job: number): () => void { return this.hold(runsKey(id, job)); }
  private hold(key: string): () => void {
    this.views.set(key, (this.views.get(key) ?? 0) + 1); void this.read(key);
    return () => { const n = (this.views.get(key) ?? 1) - 1; if (n > 0) this.views.set(key, n); else this.views.delete(key); };
  }
  /** the jobs or the runs of bot `id` changed (the hub's `bot_jobs`, or the owner's own change here): what is shown of them is read again */
  changed(id: string) { for (const k of this.views.keys()) if (k === id || k.startsWith(`${id}#`)) void this.read(k); }
  /** the hub's socket came back: everything shown is read again */
  reconnected() { for (const k of this.views.keys()) void this.read(k); }
  /** read a list (`bot`) or the runs of a job (`bot#job`) */
  async read(key: string): Promise<void> {
    if (this.busy.has(key)) { this.again.add(key); return; }
    this.busy.add(key);
    const [id, n] = key.split('#');
    try { if (n === undefined) await this.readList(id); else await this.readRuns(key, id, Number(n)); }
    finally { this.busy.delete(key); if (this.again.delete(key) && this.views.get(key)) void this.read(key); }
  }
  private async readList(id: string) {
    const was = this.lists[id];
    this.lists[id] = { value: was?.value ?? null, err: was?.err ?? '', loading: true, at: was?.at ?? 0 };
    try { const v = listOf(await jobsApi.list(id)); if (!v) throw new Error(t('bj.badAnswer')); this.lists[id] = { value: v, err: '', loading: false, at: Date.now() }; }
    catch (e) { this.lists[id] = { value: was?.value ?? null, err: msg(e), loading: false, at: was?.at ?? 0 }; }
  }
  private async readRuns(key: string, id: string, job: number) {
    const was = this.runs[key];
    this.runs[key] = { value: was?.value ?? null, err: was?.err ?? '', loading: true, at: was?.at ?? 0 };
    try { const v = runsOf(await jobsApi.runs(id, job)); if (!v) throw new Error(t('bj.badAnswer')); this.runs[key] = { value: v, err: '', loading: false, at: Date.now() }; }
    catch (e) { this.runs[key] = { value: was?.value ?? null, err: msg(e), loading: false, at: was?.at ?? 0 }; }
  }
  /** the owner's zone for the preview of a schedule: read when the form opens, once an hour at most (the service's table reaches half a year);
   *  not read — the preview names no times */
  async loadZone() {
    if (this.zoneBusy || (this.zone && Date.now() - this.zoneAt < 3_600_000)) return;
    this.zoneBusy = true;
    try {
      const r = await agents.routines();
      const ok = Array.isArray(r.utc_offsets) && r.utc_offsets.length <= 64 && r.utc_offsets.every(x => Array.isArray(x) && x.length === 2 && x.every(n => typeof n === 'number' && Number.isFinite(n)));
      this.zone = { offsets: ok && r.utc_offsets!.length ? r.utc_offsets! : [[0, typeof r.utc_offset_min === 'number' ? r.utc_offset_min : 0]], name: typeof r.timezone === 'string' ? r.timezone : null };
      this.zoneAt = Date.now();
    } catch { /* (the preview says whether the expression is a schedule, and no times) */ } finally { this.zoneBusy = false; }
  }
}
/** the key of the runs of job `job` of bot `id` in `jobs.runs` */
export const runsKey = (id: string, job: number) => `${id}#${job}`;
export const jobs = new JobsState();
hubTaps.add((m) => {
  if (m.kind === 'bot_jobs') { if (plainId(m.bot)) jobs.changed(m.bot); }
  else if (m.kind === 'hub_open') jobs.reconnected();
});
