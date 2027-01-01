// The one model picker of the app (ModelPicker.svelte). Like the "Mode" form it is not drawn inside a composer — a card of the
// canvas and the thread column cut and misplace a fixed box — but mounted into the root of the app, one for all composers:
// opening it from another composer closes the first. What it shows beside the conversation's own values — the limits of the
// subscriptions and the table of prices — is read here, once for every composer.
import { mount, unmount } from 'svelte';
import ModelPicker, { type ModelPickerProps, type PickChange } from './ModelPicker.svelte';
import { api, agents, type AccountLimits, type ModelPrice } from './api';
import { touch } from './state.svelte';

/** What a composer hands over: getters over its own reactive state — the open picker follows a model changed elsewhere. */
export type ModelPickerSource = Omit<ModelPickerProps, 'focus' | 'ask' | 'onclose' | 'facts' | 'control'>;
export interface ModelPickerOpen {
  /** where the focus goes: the search, or the effort slider (the "effort" entry of "Parameters",
  `/effort`) */
  focus: 'search' | 'effort';
  opener?: HTMLElement | null;
  fallback?: HTMLElement | null;
}

/** Facts the picker shows next to a route. They are the same for every conversation, so they are kept here and re-read no
 *  more often than once a minute: the core keeps the limits of a subscription for a minute as well. */
class PickerFacts {
  limits = $state<Record<string, AccountLimits>>({});
  prices = $state<Record<string, ModelPrice>>({});
  private limitsAt: Record<string, number> = {};
  private pricesAt = 0;
  /** The limit windows of one subscription. Antigravity's are not asked for here: asking starts `agy` in a workspace, and not every agy tells its quotas
   *  — they stand on the card of the account. */
  async loadLimits(ids: string[]) {
    const now = Date.now();
    await Promise.all(ids.filter(id => now - (this.limitsAt[id] ?? 0) > 60_000).map(async (id) => {
      this.limitsAt[id] = now;
      try { this.limits[id] = await api.accountLimit(id); } catch { this.limitsAt[id] = 0; }
    }));
  }
  async loadPrices() {
    if (Date.now() - this.pricesAt < 300_000) return;
    this.pricesAt = Date.now();
    try { this.prices = (await agents.settings()).prices ?? {}; } catch { this.pricesAt = 0; }
  }
}
export const pickerFacts = new PickerFacts();

class ModelPickerHost {
  /** Whose picker is open — a token of the composer (`aria-expanded` of its chip). */
  owner = $state.raw<object | null>(null);
  private focus = $state<'search' | 'effort'>('search');
  private ask = $state(0);
  private view: Record<string, unknown> | null = null;
  private host: HTMLElement | null = null;
  private opener: HTMLElement | null = null;
  private fallback: HTMLElement | null = null;
  private control: { finish: (() => void) | null } = { finish: null };

  open(owner: object, source: ModelPickerSource, how: ModelPickerOpen) {
    if (this.view && this.owner === owner) { this.focus = how.focus; this.ask++; if (how.opener) this.opener = how.opener; return; }
    this.close();
    const app = document.getElementById('app'); if (!app) return;
    const target = app.appendChild(document.createElement('div')); target.className = 'model-picker-host';
    this.owner = owner; this.focus = how.focus; this.opener = how.opener ?? null; this.fallback = how.fallback ?? null;
    const self = this, control = { finish: null as (() => void) | null }; this.control = control;
    const props: ModelPickerProps = {
      get project() { return source.project; }, get adapter() { return source.adapter; }, get caps() { return source.caps; },
      get model() { return source.model; }, get effort() { return source.effort; }, get tier() { return source.tier; }, get account() { return source.account; },
      get started() { return source.started; }, get working() { return source.working; }, get fixedEngine() { return source.fixedEngine; }, get canSwitch() { return source.canSwitch; }, get canNew() { return source.canNew; }, get next() { return source.next; }, get left() { return source.left; }, refused: source.refused, warn: source.warn, get of() { return source.of; }, get near() { return source.near; }, get anchor() { return source.anchor; },
      get focus() { return self.focus; }, get ask() { return self.ask; }, facts: pickerFacts,
      startOn: source.startOn, toAccounts: source.toAccounts, control,
      // what was chosen is handed to the composer when the picker closes: one request per setting that changed
      onclose: (change: PickChange | null) => { self.close(owner); if (change) source.apply(change); },
      apply: source.apply,
    };
    this.view = mount(ModelPicker, { target, props }); this.host = target;
  }
  /** The chip that opened the picker closes it — through the picker itself, so what was chosen is handed over. */
  toggle(owner: object, source: ModelPickerSource, how: ModelPickerOpen) {
    if (this.view && this.owner === owner) { const finish = this.control.finish; if (finish) finish(); else this.close(owner); } else this.open(owner, source, how);
  }
  /** Closes without handing anything over: the composer is gone, or another layer of the same composer takes its place. */
  close(owner?: object) {
    if (!this.view || (owner && this.owner !== owner)) return;
    const view = this.view, host = this.host, opener = this.opener, fallback = this.fallback;
    this.view = null; this.host = null; this.owner = null; this.opener = null; this.fallback = null;
    void unmount(view); host?.remove();
    queueMicrotask(() => {
      const held = document.activeElement;
      if (held && held !== document.body && held.isConnected) return;
      const shown = (el: HTMLElement | null) => !!el && el.isConnected && el.getClientRects().length > 0;
      const to = shown(opener) ? opener : touch() ? null : shown(fallback) ? fallback : null;
      if (to && !(touch() && (to instanceof HTMLTextAreaElement || to instanceof HTMLInputElement))) to.focus({ preventScroll: true });
    });
  }
}
export const modelPicker = new ModelPickerHost();
