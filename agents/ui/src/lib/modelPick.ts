// What the model picker (ModelPicker.svelte) is made of, without the screen: the routes a model is reached by, the rows of a
// route, the stops of the effort slider, the search. A model here is chosen together with its route — a subscription of the
// engine, a key, another proxy, or the gate of the project — because the route says who pays and which limits apply; the
// picker lists the same engine list under every route and, under the gate, the whole catalogue of the proxy as well (any of
// its models is accepted by any engine: Claude Code runs GPT through the gate, Codex — Opus).
import { byFamily, byProvider, specialModels, type Account, type AccountLimits, type Caps, type GateModel, type LimitWindow, type ModelPrice } from './api';

/** The models of DeepSeek Harness on a DeepSeek key where there is no conversation on that route to ask (agentd dsh.rs: the
 *  harness's built-in catalogue of 0.3.0-rc.4 — the default first), and the window DeepSeek gives them. */
export const DSH_KEY_MODELS: readonly string[] = ['deepseek-official/deepseek-flash', 'deepseek-official/deepseek-v4-pro'];
const DSH_KEY_WINDOW = 1_048_576;
/** A workflow mode Claude Code keeps among its effort levels: a toggle beside the slider, not a stop of it. */
export const ULTRACODE = 'ultracode';
const RANK = ['none', 'off', 'minimal', 'low', 'medium', 'high', 'xhigh', 'max', 'ultra', 'persistent'];
const rank = (level: string) => { const i = RANK.indexOf(level); return i < 0 ? RANK.length : i; };

/** The stops of the slider: the levels of a model, the weakest first; `ultracode` is told apart. */
export function effortStops(levels: readonly string[] | null | undefined): { stops: string[]; ultracode: boolean } {
  const list = (levels ?? []).filter((l): l is string => typeof l === 'string' && !!l);
  return { stops: list.filter(l => l !== ULTRACODE).map((l, i) => ({ l, i })).sort((a, b) => rank(a.l) - rank(b.l) || a.i - b.i).map(x => x.l), ultracode: list.includes(ULTRACODE) };
}
/** The level a model takes when the wished one is not among its own: the nearest below, else its weakest. */
export function nearestLevel(stops: readonly string[], wish: string | null | undefined): string | null {
  if (!wish || !stops.length) return null;
  if (stops.includes(wish)) return wish;
  const below = stops.filter(s => rank(s) <= rank(wish));
  return below.length ? below[below.length - 1] : stops[0];
}

export type RouteKind = 'gate' | 'subscription' | 'api_key' | 'proxy';
/** The route of a conversation by its account: none — the gate of the project. */
export const routeKind = (a: Account | null | undefined): RouteKind => (!a ? 'gate' : a.kind === 'subscription' ? 'subscription' : a.kind === 'proxy' ? 'proxy' : 'api_key');
/** The channel of the proxy that serves an engine's own models. */
export const channelOf = (engine: string | null | undefined): string | null => (engine === 'claude' || engine === 'codex' || engine === 'antigravity' ? engine : null);
/** A window of context in the short form of the model menu: 1M, 200k. */
export const winText = (n?: number | null): string => (n ? (n >= 1e6 ? `${Math.round(n / 1e5) / 10}M` : `${Math.round(n / 1000)}k`) : '');
const num = (n: number) => String(+n.toFixed(n < 1 ? 3 : 2));
/** The price of a model for a million tokens, in and out — from the table of prices, by the id without its client-side tags. */
export function priceText(prices: Record<string, ModelPrice> | null | undefined, id: string | null | undefined): string {
  if (!prices || !id) return '';
  // (without the route DeepSeek Harness and pi name a model by: the row is the model's)
  const p = prices[id.replace(/\[1m\]$/, '').replace(/:batch$/, '').replace(/^(agentverse-gate|deepseek-official)\//, '')];
  return p && typeof p.input === 'number' && typeof p.output === 'number' && (p.input > 0 || p.output > 0) ? `$${num(p.input)} / $${num(p.output)}` : '';
}

/** A row of the list: a model on a route. `value` null — the engine's own default. */
export interface PickRow {
  value: string | null; label: string; hint: string; context: number | null;
  /** levels, tiers and the fast mode as the engine's catalogue says them for this model; undefined — the catalogue is silent
   *  (a model of the proxy the engine does not list): the engine's general list applies */
  efforts?: string[]; defEffort?: string | null; tiers?: { id: string; name: string; description?: string }[]; fast?: boolean;
  /** a model of the proxy's catalogue: its channel and what kind it is */
  gate?: GateModel;
}
/** What Claude Code's "default" entry stands for: its description reads "Use the default model (currently X) · …", and X may
 *  carry brackets of its own ("Opus 5.5 (1M context)"). */
export function defaultOf(description: string | null | undefined): string {
  const m = (description ?? '').match(/currently\s+(.+?)\)\s*(?:·|$)/i) ?? (description ?? '').match(/currently\s+([^·]+)/i);
  let cur = (m?.[1] ?? '').trim();
  // a closing bracket that closes the phrase, not the name
  while (cur.endsWith(')') && (cur.match(/\)/g) ?? []).length > (cur.match(/\(/g) ?? []).length) cur = cur.slice(0, -1).trim();
  return cur;
}
/** The engine's own list as the conversation's adapter reports it (`caps.models`), the default first. */
export function ownRows(engine: string, caps: Caps | null, say: { default: string; context: (id: string) => number | null }): PickRow[] {
  // (a value listed twice is one row: the list is keyed by it)
  const seen = new Set<string>();
  const list = (caps?.models ?? []).filter(m => !m.hidden).filter(m => { const k = m.value ?? ''; if (seen.has(k)) return false; seen.add(k); return true; });
  const one = (m: Caps['models'][number]): PickRow => ({
    value: m.value || null, label: m.label ?? m.value ?? '', hint: m.description ?? '', context: ((m as { context?: number }).context ?? (m.value ? say.context(m.value) : null)) || null,
    efforts: Array.isArray(m.efforts) ? m.efforts : undefined, defEffort: m.default_effort ?? null, tiers: m.tiers, fast: m.fast === true,
  });
  if (engine === 'claude') {
    // the CLI's own first entry is "default": its description names the model it stands for
    const def = list.find(m => m.value === 'default'); const cur = defaultOf(def?.description);
    return [{ value: null, label: say.default, hint: cur, context: null, efforts: Array.isArray(def?.efforts) ? def!.efforts : undefined, fast: def?.fast === true }, ...list.filter(m => m.value && m.value !== 'default').map(one)];
  }
  const def = list.find(m => m.default);
  return [{ value: null, label: say.default, hint: def?.label ?? def?.value ?? '', context: null, efforts: Array.isArray(def?.efforts) ? def!.efforts : undefined, defEffort: def?.default_effort ?? null, tiers: def?.tiers, fast: def?.fast === true }, ...list.filter(m => m.value).map(one)];
}
/** The same for an engine there is no conversation of: ids from the built-in list or the engine's channel of the proxy. */
export function listedRows(ids: readonly string[], catalog: GateModel[], say: { default: string }): PickRow[] {
  // (a model of DeepSeek Harness's own route is no model of the proxy's catalogue: its name is its id without the route)
  const name = (id: string) => { if (id.startsWith('deepseek-official/')) return { label: id.slice('deepseek-official/'.length), context: DSH_KEY_WINDOW }; const g = catalog.find(m => m.id === id.replace(/^agentverse-gate\//, '')); return { label: g?.name && g.name !== g.id ? g.name : id.replace(/^agentverse-gate\//, ''), context: g?.context ?? null }; };
  return [{ value: null, label: say.default, hint: '', context: null }, ...[...new Set(ids)].map(id => ({ value: id, hint: '', ...name(id) }))];
}
/** A model of the proxy as a row. */
export const gateRow = (m: GateModel, engine: string): PickRow => ({ value: engine === 'pi' || engine === 'omp' || engine === 'dsh' ? `agentverse-gate/${m.id}` : m.id, label: m.name && m.name !== m.id ? m.name : m.id, hint: m.name && m.name !== m.id ? m.id : '', context: m.context ?? null, gate: m });
/** "All models" of the gate: channels, families inside a big channel, and the special-purpose models apart — the grouping of
 *  the old model menu. */
export function gateTree(catalog: GateModel[]): { channels: { key: string; title: string; count: number; families: { family: string; models: GateModel[] }[] }[]; special: { key: string; title: string; models: GateModel[] }[]; chat: number; specialCount: number } {
  const groups = byProvider(catalog), special = specialModels(catalog);
  return { channels: groups.map(g => ({ key: g.key, title: g.title, count: g.models.length, families: byFamily(g.models) })), special: byProvider(special, true), chat: groups.reduce((n, g) => n + g.models.length, 0), specialCount: special.length };
}

/** The window of a subscription that is the closest to its limit, of those not yet reset. */
export function tightest(l: AccountLimits | null | undefined, now = Date.now()): LimitWindow | null {
  const live = (l?.windows ?? []).filter(w => typeof w.used_pct === 'number' && (!w.resets_at || Date.parse(w.resets_at) > now));
  return live.length ? live.reduce((a, b) => (b.used_pct > a.used_pct ? b : a)) : null;
}

/** A search: every word of the query is found in a row's words; the last word may be a level of effort ("opus max"). */
export function parseQuery(q: string, levels: readonly string[]): { words: string[]; level: string } {
  const norm = (s: string) => s.toLowerCase().replace(/[-_]/g, '.');
  const words = q.trim().split(/\s+/).filter(Boolean).map(norm);
  let level = '';
  if (words.length > 1 && levels.includes(words[words.length - 1])) level = words.pop()!;
  return { words, level };
}
export const matches = (words: readonly string[], ...hay: (string | null | undefined)[]): boolean => { const h = hay.filter(Boolean).join(' ').toLowerCase().replace(/[-_]/g, '.'); return words.every(w => h.includes(w)); };
