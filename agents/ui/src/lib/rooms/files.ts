// "Files": files of any kind, the owner's and those a bot gives back. What the field, the feed and a message on its way ask of it. Where their bytes are kept
// and how they go to the host is lib/uploads.ts and lib/outbox.ts.
import type { Action } from 'svelte/action';
import { api, told } from '../api';
import { IS_DIR, WS_DOWN, WS_SILENT } from '../i18n/said';
import { hurried } from '../fileLook';
import { t, tn } from '../i18n';
import { againFull } from '../outbox';
import { data, msg } from '../state.svelte';
import { toast } from '../toast.svelte';
import { roomRefusal, uploadApi, type Term } from '../roomsLite';
import { askRoom } from './ask';
import { placeOf } from './say';
export { hurried, iconOf, leaves, local, sizeWords } from '../fileLook';
export { roomFor } from '../roomsLite';

/** the service has this part: nothing of it is drawn before */
export const hasFiles = (): boolean => data.knows('room_files') === true;


// ---------- the store of the host is full
/** "Delete old files": asked, for it is in all the rooms and cannot be brought back; then whatever had no room for its files goes by itself. true — they are deleted */
export async function askFree(days: Term): Promise<boolean> {
  const done = await askRoom({ title: tn('rm.fl.freeAsk', days), lines: [t('rm.fl.freeLose')], yes: t('rm.q.delYes'), bad: true, go: () => uploadApi.free(days).then(() => '', (e) => roomRefusal(e)) }); if (done) await againFull(); return done;
}

// ---------- the links of an answer that have no scheme — `[report](out/report.pdf)` — are files of the
// workspace
/** …the path such a link names, from `dir`, the directory of the bot's chat; null — it is an address, or a place in the text; '' — from a directory nobody knows. (It is encoded as links are; the number of a line behind it is no part of the name) */
export function pathOf(href: string | null, dir: string): string | null {
  if (!href || /^(?:[a-z][a-z\d+.-]*:|\/\/|[?#])/i.test(href)) return null; let p = href.replace(/[?#].*$/, ''); try { p = decodeURIComponent(p); } catch { /* it is a name as it stands */ } p = p.replace(/:\d+(?::\d+)?$/, '');
  const home = /^~(?=\/)/.test(p); if (!home && !p.startsWith('/')) { if (!dir) return ''; p = `${dir}/${p}`; }
  const out: string[] = []; for (const x of p.slice(home ? 1 : 0).split('/')) if (x === '..') out.pop(); else if (x && x !== '.') out.push(x); return `${home ? '~' : ''}/${out.join('/')}`;
}
/** The browser takes it by itself, with its own word of how far it is: the bytes do not pass through the page */
function save(href: string, name: string): void { const a = document.createElement('a'); a.href = href; a.download = name; document.body.append(a); a.click(); a.remove(); }
/** Why a file of workspace `ws` did not come, in the owner's words: the core's sentences name its own parts ("agentd: 404 — not found", "workspace … is not
running") */
export function whyNot(e: unknown, ws: string): string {
  const words = msg(e), known = told(e), [, code = '', said = words] = /^agentd: (\d{3}) — ([^]*)$/.exec(words) ?? [], own = known.replace(/^agentd: \d{3} — /, ''); if (placeOf(ws) === 'down' || WS_DOWN.test(known)) return t('rm.fl.stands');
  return code === '404' ? t('rm.fl.noSuch') : IS_DIR.test(own) ? t('rm.fl.isDir') : WS_SILENT.test(own) ? t('rm.fl.silent') : said;
}
/** A press on one downloads the file; where it cannot — the workspace is stopped, there is no such file, the directory is not known —, why is said: a link of the browser would lead to a page that is not there. A picture an answer shows by such
 *  a path is drawn from there: the address of the app has none like it */
export const wsLinks: Action<HTMLElement, { ws: string; dir: string }> = (el, given) => {
  let of = given;
  const on = async (e: MouseEvent) => {
    if (!hasFiles() || (e.type === 'auxclick' && e.button !== 1)) return; const path = pathOf((e.target as Element | null)?.closest('a[href]')?.getAttribute('href') ?? null, of.dir); if (path === null) return; e.preventDefault(); if (hurried(`${of.ws}:${path}`)) return;
    if (!path) return void toast(t('rm.fl.noDir'), 'bad');
    // (asked for its last byte first: the browser says nothing of why a file did not come)
    try { await api.fsTail(of.ws, path, 1); save(api.fsFileUrl(of.ws, path, true), path.split('/').pop()!); } catch (x) { toast(t('rm.fl.noLink', { why: whyNot(x, of.ws) }), 'bad'); }
  }, torn = (e: Event) => {
    const img = e.target; if (!hasFiles() || !(img instanceof HTMLImageElement) || img.dataset.ws !== undefined) return; const path = pathOf(img.getAttribute('src'), of.dir); if (path) { img.dataset.ws = ''; img.src = api.fsFileUrl(of.ws, path); }
  };
  el.addEventListener('click', on); el.addEventListener('auxclick', on); el.addEventListener('error', torn, true);
  return { update(v) { of = v; }, destroy() { el.removeEventListener('click', on); el.removeEventListener('auxclick', on); el.removeEventListener('error', torn, true); } };
};
